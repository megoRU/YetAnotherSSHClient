use super::*;
use alacritty_terminal::{grid::BidirectionalIterator, term::cell::Flags};
use regex::Regex;
use std::{ops::RangeInclusive, sync::LazyLock};

static WEB_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:https?|HTTPS?)://[^\s"'!*(){}|\\^<>\x60]*[^\s"':,.!?{}|\\^~\[\]\x60()<>]"#)
        .expect("URL pattern")
});

#[derive(PartialEq, Eq)]
pub(super) struct Link {
    pub uri: String,
    cells: RangeInclusive<CellPoint>,
}

pub(super) struct HoveredLink {
    pub link: Link,
    pub pointer: Point<Pixels>,
}

impl Link {
    pub fn contains(&self, cell: CellPoint) -> bool {
        self.cells.contains(&cell)
    }
}

fn web_url(uri: &str) -> bool {
    reqwest::Url::parse(uri)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

impl Terminal {
    pub(super) fn link_at_pixel(&self, pixel: Point<Pixels>) -> Option<Link> {
        let geometry = self
            .geometry
            .filter(|geometry| self.ready && geometry.bounds.contains(&pixel))?;
        let grid = self.term.grid();
        let (mut position, _) =
            geometry.cell_at(pixel, grid.display_offset(), self.history_motion.shift);
        if grid[position].flags.contains(Flags::WIDE_CHAR_SPACER) && position.column.0 > 0 {
            position.column -= 1;
        }
        let last_column = grid.last_column();
        let wraps = |line| {
            grid[CellPoint::new(line, last_column)]
                .flags
                .contains(Flags::WRAPLINE)
        };
        let mut first = position.line;
        let mut last = position.line;
        let limit = (2048 / grid.columns()).max(1);
        for _ in 0..limit {
            if first <= grid.topmost_line() || !wraps(first - 1) {
                break;
            }
            first -= 1;
        }
        for _ in 0..limit {
            if last >= grid.bottommost_line() || !wraps(last) {
                break;
            }
            last += 1;
        }
        if let Some(hyperlink) = grid[position].hyperlink() {
            if !web_url(hyperlink.uri()) {
                return None;
            }
            let mut start = position;
            let mut end = position;
            let mut iter = grid.iter_from(position);
            while let Some(cell) = iter.prev() {
                if cell.point.line < first || cell.hyperlink().as_ref() != Some(&hyperlink) {
                    break;
                }
                start = cell.point;
            }
            for cell in grid.iter_from(position) {
                if cell.point.line > last || cell.hyperlink().as_ref() != Some(&hyperlink) {
                    break;
                }
                end = cell.point;
            }
            return Some(Link {
                uri: hyperlink.uri().into(),
                cells: start..=end,
            });
        }

        let mut text = String::new();
        let mut offsets = Vec::new();
        let mut clicked = None;
        for row in first.0..=last.0 {
            for col in 0..grid.columns() {
                let point = CellPoint::new(Line(row), Column(col));
                let cell = &grid[point];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                if point == position {
                    clicked = Some(text.len());
                }
                offsets.push((text.len(), point));
                text.push(cell.c);
                if let Some(marks) = cell.zerowidth() {
                    text.extend(marks);
                }
            }
        }
        let clicked = clicked?;
        let matched = WEB_LINK
            .find_iter(&text)
            .find(|matched| matched.range().contains(&clicked) && web_url(matched.as_str()))?;
        let first =
            offsets[offsets.partition_point(|(offset, _)| *offset <= matched.start()) - 1].1;
        let last = offsets[offsets.partition_point(|(offset, _)| *offset < matched.end()) - 1].1;
        Some(Link {
            uri: matched.as_str().into(),
            cells: first..=last,
        })
    }

    pub(super) fn update_link_hover(
        &mut self,
        pointer: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let next = pointer.and_then(|pointer| {
            self.link_at_pixel(pointer)
                .map(|link| HoveredLink { link, pointer })
        });
        if self.hovered_link.as_ref().map(|hover| &hover.link)
            != next.as_ref().map(|hover| &hover.link)
        {
            self.hovered_link = next;
            cx.notify();
        }
    }

    pub(super) fn link_tooltip(
        &self,
        c: &Client,
        window: &Window,
    ) -> Option<impl IntoElement + use<>> {
        let hover = self.hovered_link.as_ref()?;
        let bounds = self.geometry?.bounds;
        if !bounds.contains(&window.mouse_position()) {
            return None;
        }
        let p = c.ssh_ui_palette(window);
        let accent = p.accent;
        let mut background = rgb(p.background);
        background.r *= 0.94;
        background.g *= 0.94;
        background.b *= 0.94;
        let font_size = px(c.small_font(2.));
        let family = c.config.ui_font_name.clone();
        let click = c.t("terminal.linkClick");
        let hint = c.t("terminal.linkOpenHint");
        let text_width = |text: &str, weight| {
            let mut font = font(family.clone());
            font.weight = weight;
            window
                .text_system()
                .shape_line(
                    text.to_owned().into(),
                    font_size,
                    &[TextRun {
                        len: text.len(),
                        font,
                        ..Default::default()
                    }],
                    None,
                )
                .width
        };
        let width = px(65.)
            + text_width("Ctrl", FontWeight::SEMIBOLD)
            + text_width("+", FontWeight::SEMIBOLD)
            + text_width(&click, FontWeight::SEMIBOLD)
            + text_width(&hint, FontWeight::MEDIUM);
        let left = bounds.left() - px(5.);
        let right = (bounds.right() + px(4.) - width).max(left);
        let x = (hover.pointer.x - width / 2.).clamp(left, right);
        let above = hover.pointer.y - (bounds.top() - px(10.)) >= px(72.);
        let (anchor, y) = if above {
            (Anchor::BottomLeft, hover.pointer.y - px(20.))
        } else {
            (Anchor::TopLeft, hover.pointer.y + px(20.))
        };
        let kbd = |text: String| {
            div()
                .rounded(px(5.))
                .border_1()
                .border_color(rgba((accent << 8) | 148))
                .bg(rgba((accent << 8) | 31))
                .px(px(6.))
                .py(px(3.))
                .child(text)
        };
        Some(
            anchored()
                .anchor(anchor)
                .position(point(x, y))
                .snap_to_window_with_margin(px(10.))
                .child(
                    row()
                        .gap(px(5.))
                        .px(px(9.))
                        .py(px(7.))
                        .bg(background)
                        .rounded(px(9.))
                        .border_1()
                        .border_color(rgba((accent << 8) | 122))
                        .shadow_lg()
                        .font_family(family)
                        .text_size(font_size)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(accent))
                        .line_height(relative(1.))
                        .whitespace_nowrap()
                        .child(kbd("Ctrl".into()))
                        .child(div().opacity(0.72).child("+"))
                        .child(kbd(click))
                        .child(
                            div()
                                .ml(px(2.))
                                .text_color(rgb(p.text))
                                .font_weight(FontWeight::MEDIUM)
                                .child(hint),
                        ),
                ),
        )
    }
}
