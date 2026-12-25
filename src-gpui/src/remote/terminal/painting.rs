use super::*;
use crate::ui::TerminalPalette;
use alacritty_terminal::{
    grid::Indexed,
    term::cell::{Cell, Flags},
    vte::ansi::{Color, NamedColor, Rgb},
};
use regex::Regex;
use std::sync::LazyLock;

impl TerminalPalette {
    pub(super) fn indexed_rgb(&self, index: usize) -> Rgb {
        let value = match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let i = (index - 16) as u32;
                let level = |n| if n == 0 { 0 } else { 55 + 40 * n };
                (level(i / 36) << 16) | (level(i / 6 % 6) << 8) | level(i % 6)
            }
            232..=255 => (8 + 10 * (index as u32 - 232)) * 0x010101,
            257 => self.background,
            258 => self.cursor,
            259..=266 => self.ansi[index - 259],
            _ => self.foreground,
        };
        Rgb {
            r: (value >> 16) as u8,
            g: (value >> 8) as u8,
            b: value as u8,
        }
    }

    fn ansi_color(&self, color: Color, colors: &alacritty_terminal::term::color::Colors) -> Hsla {
        let rgb_value = match color {
            Color::Spec(rgb) => rgb,
            Color::Named(name) => colors[name].unwrap_or_else(|| self.indexed_rgb(name as usize)),
            Color::Indexed(index) => {
                colors[usize::from(index)].unwrap_or_else(|| self.indexed_rgb(index.into()))
            }
        };
        rgb(u32::from_be_bytes([
            0,
            rgb_value.r,
            rgb_value.g,
            rgb_value.b,
        ]))
        .into()
    }
}

static ADDRESSES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:[0-9]{1,3}\.){3}[0-9]{1,3}|(?:[0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}|(?:[0-9a-fA-F]{1,4}:){1,7}:(?:[0-9a-fA-F]{1,4}:)*[0-9a-fA-F]{0,4}|::(?:[0-9a-fA-F]{1,4}:)*[0-9a-fA-F]{1,4}").unwrap()
});
static KEYWORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:ERROR|WARNING|WARN|OK|INFO|DEBUG)\b").unwrap());

fn highlights(text: &str, keywords: bool, ranges: &mut Vec<(std::ops::Range<usize>, u32)>) {
    if text.contains(['.', ':']) {
        for m in ADDRESSES.find_iter(text) {
            let adjacent = [
                text[..m.start()].chars().next_back(),
                text[m.end()..].chars().next(),
            ];
            let ipv4 = m.as_str().contains('.');
            if adjacent.iter().flatten().all(|c| {
                if ipv4 {
                    !c.is_ascii_digit()
                } else {
                    !c.is_ascii_hexdigit() && *c != ':'
                }
            }) {
                ranges.push((m.range(), 0xd2549a));
            }
        }
    }
    if keywords {
        ranges.extend(KEYWORDS.find_iter(text).map(|m| {
            let color = match m.as_str().to_ascii_uppercase().as_str() {
                "ERROR" => 0xef4444,
                "WARN" | "WARNING" => 0xfbbf24,
                "OK" => 0x4ade80,
                "INFO" => 0x60a5fa,
                _ => 0xc084fc,
            };
            (m.range(), color)
        }));
        ranges.sort_unstable_by_key(|(range, _)| range.start);
    }
}

struct GlyphRun {
    column: usize,
    columns: usize,
    text: String,
    style: TextRun,
}

impl GlyphRun {
    fn paint(mut self, geometry: Geometry, y: Pixels, font_size: Pixels, window: &mut Window) {
        self.style.len = self.text.len();
        let x = geometry.bounds.origin.x + geometry.cell.width * self.column as f32;
        let baseline = y + geometry.baseline;
        let width = geometry.cell.width * self.columns as f32;
        let ascii = self.text.is_ascii();
        let shaped = window.text_system().shape_line(
            self.text.into(),
            font_size,
            std::slice::from_ref(&self.style),
            None,
        );
        let origin = |glyph: &ShapedGlyph| {
            // В ASCII один байт соответствует одной колонке. Шейпер сохраняет
            // свои смещения для комбинированных символов внутри одной ячейки.
            let offset = if ascii {
                geometry.cell.width * glyph.index as f32
            } else {
                glyph.position.x
            };
            point(x + offset, baseline + glyph.position.y)
        };
        let foreground = self.style.color;
        window.paint_layer(|window| {
            for run in &shaped.runs {
                for glyph in run.glyphs.iter() {
                    if glyph.is_emoji {
                        let _ = window.paint_emoji(origin(glyph), run.font_id, glyph.id, font_size);
                    } else {
                        let _ = window.paint_glyph(
                            origin(glyph),
                            run.font_id,
                            glyph.id,
                            font_size,
                            foreground,
                        );
                    }
                }
            }
        });
        if cfg!(windows) && foreground.a == 1. {
            // По сравнению с Canvas WebView2 у DirectWrite в GPUI слабее
            // покрытие по краям. Повтор маски сохраняет цвет полных пикселей
            // и добавляет 0.45 * alpha * (1 - alpha) на сглаженных границах.
            let edge = foreground.opacity(0.45);
            window.paint_layer(|window| {
                for run in &shaped.runs {
                    for glyph in run.glyphs.iter().filter(|glyph| !glyph.is_emoji) {
                        let _ = window.paint_glyph(
                            origin(glyph),
                            run.font_id,
                            glyph.id,
                            font_size,
                            edge,
                        );
                    }
                }
            });
        }
        if let Some(underline) = &self.style.underline {
            let offset = underline_y_offset(geometry.cell.height, shaped.ascent, shaped.descent)
                - (geometry.cell.height + shaped.ascent - shaped.descent) / 2.;
            window.paint_underline(point(x, baseline + offset), width, underline);
        }
        if let Some(strikethrough) = &self.style.strikethrough {
            window.paint_strikethrough(
                point(x, y + geometry.cell.height / 2.),
                width,
                strikethrough,
            );
        }
    }
}

impl Terminal {
    pub(super) fn paint_grid(
        &self,
        geometry: Geometry,
        theme: TerminalPalette,
        font: &Font,
        font_size: Pixels,
        highlight: Option<bool>,
        window: &mut Window,
    ) {
        let content = self.term.renderable_content();
        let default_background = content.colors[NamedColor::Background].is_none();
        let focused = self.focus.is_focused(window) && window.is_window_active();
        let draw_cursor = content.display_offset == 0
            && content.cursor.shape != CursorShape::Hidden
            && (!focused || !self.term.cursor_style().blinking || self.cursor_on);
        // Include the row entering above Alacritty's whole-row viewport.
        let grid = self.term.grid();
        let shift = self.history_motion.shift;
        let extra = if shift > px(0.) && content.display_offset < grid.history_size() {
            grid.columns()
        } else {
            0
        };
        let leading = (0..extra).map(|column| {
            let point = CellPoint::new(Line(-(content.display_offset as i32) - 1), Column(column));
            Indexed {
                point,
                cell: &grid[point],
            }
        });
        let mut cells = leading.chain(content.display_iter).peekable();
        let mut line = Vec::with_capacity(geometry.grid.columns());
        let mut text = String::new();
        let mut ranges = Vec::new();
        while let Some(first) = cells.next() {
            let row = first.point.line;
            line.push(first);
            while cells.peek().is_some_and(|cell| cell.point.line == row) {
                line.extend(cells.next());
            }
            let y = geometry.bounds.origin.y
                + shift
                + geometry.cell.height * (row.0 + content.display_offset as i32) as f32;
            ranges.clear();
            if let Some(keywords) = highlight
                && let Some(last) = line.iter().rposition(|cell| cell.c != ' ')
            {
                // Сохраняем байтовые смещения в начале строки, пропускаем пустой хвост.
                text.clear();
                text.extend(line[..=last].iter().map(|cell| cell.c));
                highlights(&text, keywords, &mut ranges);
            }
            let mut ranges = ranges.iter().peekable();
            let mut byte_offset = 0;
            let mut run: Option<GlyphRun> = None;
            for Indexed {
                point: position,
                cell,
            } in line.drain(..)
            {
                let col = position.column.0;
                let start = byte_offset;
                byte_offset += cell.c.len_utf8();
                // Skip unused columns without cloning the font or converting colors.
                if default_background
                    && cell.c == ' '
                    && cell.bg == Color::Named(NamedColor::Background)
                    && cell.flags.is_empty()
                    && content.selection.is_none()
                    && self.hovered_link.is_none()
                    && !(draw_cursor && content.cursor.point == position)
                {
                    continue;
                }
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                while ranges.peek().is_some_and(|(range, _)| range.end <= start) {
                    ranges.next();
                }
                let colored = ranges
                    .peek()
                    .filter(|(range, _)| range.contains(&start))
                    .map(|(_, color)| *color);
                let mut fg = theme.ansi_color(cell.fg, content.colors);
                let mut bg = theme.ansi_color(cell.bg, content.colors);
                if cell.flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                } else if let Some(color) =
                    colored.filter(|_| cell.fg == Color::Named(NamedColor::Foreground))
                {
                    fg = rgb(color).into();
                }
                let origin = point(
                    geometry.bounds.origin.x + geometry.cell.width * col as f32,
                    y,
                );
                let wide = cell.flags.contains(Flags::WIDE_CHAR);
                let bounds = Bounds::new(
                    origin,
                    size(
                        geometry.cell.width * if wide { 2. } else { 1. },
                        geometry.cell.height,
                    ),
                );
                if bg != rgb(theme.background).into() {
                    window.paint_quad(fill(bounds, bg));
                }
                if content
                    .selection
                    .is_some_and(|selection| selection.contains(position))
                {
                    window.paint_quad(fill(bounds, rgba(theme.selection)));
                }
                if draw_cursor && content.cursor.point == position {
                    let color = theme.ansi_color(Color::Named(NamedColor::Cursor), content.colors);
                    match content.cursor.shape {
                        CursorShape::Block if focused => {
                            window.paint_quad(fill(bounds, color));
                            fg = rgb(theme.background).into();
                        }
                        CursorShape::Underline => window.paint_quad(fill(
                            Bounds::new(
                                point(origin.x, bounds.bottom() - px(2.)),
                                size(bounds.size.width, px(2.)),
                            ),
                            color,
                        )),
                        CursorShape::Beam => window.paint_quad(fill(
                            Bounds::new(origin, size(px(2.), geometry.cell.height)),
                            color,
                        )),
                        _ => window.paint_quad(outline(bounds, color, BorderStyle::Solid)),
                    }
                }
                let mut style = glyph_style(cell, font, fg);
                if self
                    .hovered_link
                    .as_ref()
                    .is_some_and(|hover| hover.link.contains(position))
                {
                    style.underline = Some(UnderlineStyle {
                        color: Some(style.color),
                        thickness: px(1.),
                        wavy: false,
                    });
                }
                let plain = cell.c.is_ascii() && cell.zerowidth().is_none();
                if run.as_ref().is_some_and(|run| {
                    run.style != style || !plain || run.column + run.columns != col
                }) && let Some(run) = run.take()
                {
                    run.paint(geometry, y, font_size, window);
                }
                if cell.flags.contains(Flags::HIDDEN)
                    || (cell.c == ' ' && style.underline.is_none() && style.strikethrough.is_none())
                {
                    continue;
                }
                if plain {
                    let run = run.get_or_insert_with(|| GlyphRun {
                        column: col,
                        columns: 0,
                        text: String::new(),
                        style,
                    });
                    run.columns += 1;
                    run.text.push(cell.c);
                } else {
                    let mut text = String::from(cell.c);
                    if let Some(marks) = cell.zerowidth() {
                        text.extend(marks);
                    }
                    GlyphRun {
                        column: col,
                        columns: if wide { 2 } else { 1 },
                        text,
                        style,
                    }
                    .paint(geometry, y, font_size, window);
                }
            }
            if let Some(run) = run {
                run.paint(geometry, y, font_size, window);
            }
        }
    }
}

fn glyph_style(cell: &Cell, font: &Font, mut color: Hsla) -> TextRun {
    let flags = cell.flags;
    let mut font = font.clone();
    if flags.contains(Flags::BOLD) {
        font.weight = FontWeight::BOLD;
    }
    if flags.contains(Flags::ITALIC) {
        font.style = FontStyle::Italic;
    }
    if flags.contains(Flags::DIM) {
        color.a *= 0.66;
    }
    TextRun {
        len: 0,
        font,
        color,
        background_color: None,
        underline: flags
            .intersects(Flags::ALL_UNDERLINES)
            .then_some(UnderlineStyle {
                color: Some(color),
                thickness: px(1.),
                wavy: flags.contains(Flags::UNDERCURL),
            }),
        strikethrough: flags
            .contains(Flags::STRIKEOUT)
            .then_some(StrikethroughStyle {
                color: Some(color),
                thickness: px(1.),
            }),
    }
}
