use super::*;
use std::ops::Range;

impl Terminal {
    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Keystroke {
            key,
            key_char,
            modifiers,
        } = &event.keystroke;
        let ctrl = modifiers.control || (cfg!(target_os = "macos") && modifiers.platform);
        let copy_paste = if cfg!(target_os = "macos") {
            modifiers.platform
        } else {
            modifiers.control && modifiers.shift
        };
        let sequence = match key.as_str() {
            "tab" if ctrl && !modifiers.alt => {
                let _ = self.client.update(cx, |client, cx| {
                    client.cycle_terminal_tabs(modifiers.shift, window, cx)
                });
                None
            }
            "w" if ctrl && !modifiers.shift && !modifiers.alt && !self.is_alternate() => {
                let _ = self.client.update(cx, |client, cx| {
                    client.close_remote(self.tab, cx);
                    if let Page::Remote(tab) = client.page {
                        client.focus_remote_tab(tab, window, cx);
                    }
                });
                None
            }
            "c" if copy_paste => {
                self.copy(cx);
                None
            }
            "v" if copy_paste => {
                self.paste_from_clipboard(cx);
                None
            }
            "pageup" | "pagedown" if modifiers.shift => {
                self.apply_scrollbar_offset(window);
                self.history_motion = Default::default();
                let step = if key == "pageup" {
                    Scroll::PageUp
                } else {
                    Scroll::PageDown
                };
                self.term.scroll_display(step);
                cx.notify();
                None
            }
            _ => {
                let Some(sequence) =
                    terminal_key(key, key_char.as_deref(), modifiers, ctrl, *self.term.mode())
                else {
                    return;
                };
                Some(sequence)
            }
        };
        if let Some(sequence) = sequence {
            self.send(sequence, cx);
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    fn copy(&self, cx: &mut App) -> bool {
        if let Some(text) = self
            .term
            .selection_to_string()
            .filter(|text| !text.is_empty())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            true
        } else {
            false
        }
    }

    fn paste_from_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste(&text, cx);
        }
    }

    fn paste(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if text.is_empty() {
            return;
        }
        if self.term.mode().contains(TermMode::BRACKETED_PASTE) {
            self.send(
                format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")),
                cx,
            );
        } else {
            self.send(text, cx);
        }
    }

    pub(super) fn right_click(
        &mut self,
        _: &MouseDownEvent,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ready || !enabled {
            return;
        }
        self.focus.focus(window, cx);
        if self.copy(cx) {
            self.term.selection = None;
            cx.notify();
        } else {
            self.paste_from_clipboard(cx);
        }
        cx.stop_propagation();
    }

    pub(super) fn select_start(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(geometry) = self.geometry.filter(|_| self.ready) else {
            return;
        };
        self.focus.focus(window, cx);
        self.history_motion.wheel = ScrollMotion::default();
        let (position, side) = geometry.cell_at(
            event.position,
            self.term.grid().display_offset(),
            self.history_motion.shift,
        );
        self.pressed_link = event
            .modifiers
            .control
            .then(|| self.link_at_pixel(event.position))
            .flatten();
        if self.pressed_link.is_some() {
            return;
        }
        if !event.modifiers.shift && self.mouse_report(0, false, position, event.modifiers) {
            self.reported_mouse_press = true;
            return;
        }
        let kind = match event.click_count {
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        self.term.selection = Some(Selection::new(kind, position, side));
        self.selecting = true;
        cx.notify();
    }

    pub(super) fn select_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(geometry) = self.geometry.filter(|_| self.ready) else {
            return;
        };
        let (position, side) = geometry.cell_at(
            event.position,
            self.term.grid().display_offset(),
            self.history_motion.shift,
        );
        let mode = *self.term.mode();
        self.update_link_hover((!event.dragging()).then_some(event.position), cx);
        if self.pressed_link.is_some() {
            return;
        }
        if self.selecting && event.dragging() {
            if let Some(selection) = &mut self.term.selection {
                selection.update(position, side);
                cx.notify();
            }
        } else if mode.contains(TermMode::MOUSE_MOTION)
            || (event.dragging() && mode.contains(TermMode::MOUSE_DRAG))
        {
            self.mouse_report(
                if event.dragging() { 32 } else { 35 },
                false,
                position,
                event.modifiers,
            );
        }
    }

    pub(super) fn select_end(
        &mut self,
        event: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pressed) = self.pressed_link.take() {
            if event.modifiers.control
                && self.link_at_pixel(event.position).as_ref() == Some(&pressed)
            {
                cx.open_url(&pressed.uri);
                cx.stop_propagation();
            }
            return;
        }
        self.selecting = false;
        if std::mem::take(&mut self.reported_mouse_press)
            && let Some(geometry) = self.geometry
        {
            let (position, _) = geometry.cell_at(
                event.position,
                self.term.grid().display_offset(),
                self.history_motion.shift,
            );
            self.mouse_report(0, true, position, event.modifiers);
        }
    }

    pub(super) fn scroll(
        &mut self,
        event: &ScrollEvent,
        sensitivity: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(geometry) = self.geometry.filter(|_| self.ready) else {
            return;
        };
        let height = geometry.cell.height;
        let delta = event.delta.pixel_delta(height).y * sensitivity;
        if delta == px(0.) {
            return;
        }
        self.apply_scrollbar_offset(window);
        let mode = *self.term.mode();
        let mouse = mode.intersects(TermMode::MOUSE_MODE) && !event.modifiers.shift;
        if !mouse && !mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let direct = event.delta.precise() || cx.reduce_motion();
            self.scroll_history(height, delta, direct, window);
            self.update_link_hover(direct.then_some(event.position), cx);
            cx.notify();
            cx.stop_propagation();
            return;
        }
        // Programs using mouse reporting or alternate scrolling expect whole steps.
        self.scroll_remainder += delta / height;
        let lines = self.scroll_remainder.trunc().clamp(-1000., 1000.) as i32;
        self.scroll_remainder -= lines as f32;
        if lines == 0 {
            return;
        }
        if mouse {
            let (position, _) = geometry.cell_at(
                event.position,
                self.term.grid().display_offset(),
                self.history_motion.shift,
            );
            let button = if lines > 0 { 64 } else { 65 };
            for _ in 0..lines.unsigned_abs() {
                self.mouse_report(button, false, position, event.modifiers);
            }
        } else {
            self.send(
                if lines > 0 { "\x1bOA" } else { "\x1bOB" }.repeat(lines.unsigned_abs() as usize),
                cx,
            );
        }
        cx.stop_propagation();
    }

    fn mouse_report(
        &self,
        button: u8,
        release: bool,
        position: CellPoint,
        modifiers: Modifiers,
    ) -> bool {
        let Some(pty) = &self.pty else { return false };
        let mode = *self.term.mode();
        if position.line.0 < 0 || !mode.intersects(TermMode::MOUSE_MODE) {
            return false;
        }
        let modifier = u8::from(modifiers.shift) * 4
            + u8::from(modifiers.alt) * 8
            + u8::from(modifiers.control) * 16;
        let x = position.column.0 + 1;
        let y = position.line.0 as usize + 1;
        let report = if mode.contains(TermMode::SGR_MOUSE) {
            format!(
                "\x1b[<{};{x};{y}{}",
                button + modifier,
                if release { 'm' } else { 'M' }
            )
        } else {
            let limit = if mode.contains(TermMode::UTF8_MOUSE) {
                2015
            } else {
                95
            };
            if x > limit || y > limit {
                return true;
            }
            let button = if release { 3 } else { button };
            format!(
                "\x1b[M{}{}{}",
                char::from(button + modifier + 32),
                char::from_u32(x as u32 + 32).unwrap(),
                char::from_u32(y as u32 + 32).unwrap()
            )
        };
        let _ = pty.input.send(report);
        true
    }
}

fn terminal_key(
    key: &str,
    text: Option<&str>,
    mods: &Modifiers,
    ctrl: bool,
    mode: TermMode,
) -> Option<String> {
    let modifier = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(ctrl);
    if let Some(suffix) = match key {
        "up" => Some('A'),
        "down" => Some('B'),
        "right" => Some('C'),
        "left" => Some('D'),
        "home" => Some('H'),
        "end" => Some('F'),
        "f1" => Some('P'),
        "f2" => Some('Q'),
        "f3" => Some('R'),
        "f4" => Some('S'),
        _ => None,
    } {
        return Some(if modifier == 1 {
            let prefix = if mode.contains(TermMode::APP_CURSOR) || key.starts_with('f') {
                'O'
            } else {
                '['
            };
            format!("\x1b{prefix}{suffix}")
        } else {
            let modifier = if mods.alt && !ctrl && matches!(suffix, 'A'..='D') {
                5 + u8::from(mods.shift)
            } else {
                modifier
            };
            format!("\x1b[1;{modifier}{suffix}")
        });
    }
    if let Some(number) = match key {
        "insert" => Some(2),
        "delete" => Some(3),
        "pageup" => Some(5),
        "pagedown" => Some(6),
        "f5" => Some(15),
        "f6" => Some(17),
        "f7" => Some(18),
        "f8" => Some(19),
        "f9" => Some(20),
        "f10" => Some(21),
        "f11" => Some(23),
        "f12" => Some(24),
        _ => None,
    } {
        return Some(if modifier == 1 {
            format!("\x1b[{number}~")
        } else {
            format!("\x1b[{number};{modifier}~")
        });
    }
    let plain = match key {
        "enter" => "\r",
        "backspace" if ctrl => "\x08",
        "backspace" => "\x7f",
        "escape" => "\x1b",
        "tab" if mods.shift => "\x1b[Z",
        "tab" => "\t",
        _ if ctrl && !mods.alt => {
            let [byte] = key.as_bytes() else { return None };
            let code = match *byte {
                b'a'..=b'z' | b'@'..=b'_' => byte & 0x1f,
                b' ' | b'2' => 0,
                b'?' | b'8' => 127,
                _ => return None,
            };
            return Some(char::from(code).to_string());
        }
        _ if mods.alt && !ctrl && !mods.platform => text?,
        _ => return None,
    };
    Some(if mods.alt {
        format!("\x1b{plain}")
    } else {
        plain.into()
    })
}

impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let caret = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: caret..caret,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.paste(&text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        if !text.is_empty() {
            self.send(text.into(), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.into();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let geometry = self.geometry?;
        let cursor = self.term.renderable_content().cursor.point;
        let origin = geometry.bounds.origin
            + point(
                geometry.cell.width * cursor.column.0 as f32,
                geometry.cell.height * cursor.line.0 as f32,
            );
        Some(Bounds::new(origin, geometry.cell))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
