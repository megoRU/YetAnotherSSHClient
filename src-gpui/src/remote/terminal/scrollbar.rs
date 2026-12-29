use super::*;
use crate::wheel_motion::WheelMotion;
use gpui_base::{Scrollbar, ScrollbarHandle, ScrollbarMode};
use std::time::Instant;

#[derive(Default)]
pub(super) struct HistoryMotion {
    wheel: WheelMotion,
    // Alacritty stores whole rows. Only the displayed fraction is pixel-snapped.
    fraction: Pixels,
    pub(super) shift: Pixels,
}

#[derive(Clone)]
struct HistoryScroll {
    viewport: Bounds<Pixels>,
    line_height: Pixels,
    history: i32,
    position: Pixels,
    pending: Rc<Cell<Option<Pixels>>>,
}

impl ScrollbarHandle for HistoryScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.viewport
    }

    fn content_size(&self) -> Size<Pixels> {
        size(
            self.viewport.size.width,
            self.viewport.size.height + self.line_height * self.history as f32,
        )
    }

    fn offset(&self) -> Point<Pixels> {
        let position = self.pending.get().unwrap_or(self.position);
        point(px(0.), -self.line_height * self.history as f32 - position)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        // GPUI measures from the top, the terminal from the bottom.
        let range = self.line_height * self.history as f32;
        self.pending
            .set(Some((-range - offset.y).clamp(-range, px(0.))));
    }
}

impl Terminal {
    fn history_position(&self, height: Pixels) -> (Pixels, Pixels) {
        let grid = self.term.grid();
        let current = -height * grid.display_offset() as f32 - self.history_motion.fraction;
        (current, height * grid.history_size() as f32)
    }

    pub(super) fn stop_wheel(&mut self) {
        self.history_motion.wheel.clear();
    }

    pub(super) fn scroll_history(
        &mut self,
        height: Pixels,
        delta: Pixels,
        direct: bool,
        window: &Window,
    ) {
        let (current, range) = self.history_position(height);
        if direct {
            self.stop_wheel();
            self.set_history_position((current - delta).clamp(-range, px(0.)), height, window);
        } else {
            self.history_motion
                .wheel
                .push(current, -delta, range, Instant::now());
        }
    }

    fn set_history_position(&mut self, position: Pixels, height: Pixels, window: &Window) {
        let grid = self.term.grid();
        let rows = ((-position / height).floor() as usize).min(grid.history_size());
        let delta = rows as i32 - grid.display_offset() as i32;
        self.history_motion.fraction = if rows == grid.history_size() {
            px(0.)
        } else {
            (-position - height * rows as f32).clamp(px(0.), height)
        };
        let scale = window.scale_factor();
        self.history_motion.shift = (self.history_motion.fraction * scale).round() / scale;
        if delta != 0 {
            self.term.scroll_display(Scroll::Delta(delta));
        }
    }

    pub(super) fn advance_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(geometry) = self.geometry else {
            return;
        };
        if !self.history_motion.wheel.active() || !self.ready {
            return;
        }
        let height = geometry.cell.height;
        let (current, range) = self.history_position(height);
        let next = self
            .history_motion
            .wheel
            .advance(current, range, Instant::now());
        self.set_history_position(next, height, window);
        if !self.history_motion.wheel.active() {
            self.update_link_hover(Some(window.mouse_position()), cx);
        } else {
            window.request_animation_frame();
        }
    }

    pub(super) fn apply_scrollbar_offset(&mut self, window: &Window) {
        if let Some(position) = self.pending_scrollbar_offset.take()
            && let Some(geometry) = self.geometry
        {
            self.stop_wheel();
            self.set_history_position(position, geometry.cell.height, window);
            self.hovered_link = None;
        }
    }

    pub(super) fn history_scrollbar(&self, foreground: u32) -> Option<Scrollbar> {
        let geometry = self.geometry?;
        let history = self.term.grid().history_size() as i32;
        if self.source != Source::Ssh || !self.ready || self.is_alternate() || history == 0 {
            return None;
        }
        let mut viewport = geometry.bounds;
        viewport.size.width += RIGHT_PADDING;
        let handle = HistoryScroll {
            viewport,
            line_height: geometry.cell.height,
            history,
            position: self.history_position(geometry.cell.height).0,
            pending: self.pending_scrollbar_offset.clone(),
        };
        let foreground = Hsla::from(rgb(foreground));
        Some(
            Scrollbar::vertical(&handle)
                .mode(ScrollbarMode::Always)
                .styles(|styles| {
                    styles
                        .track(|style| style.width(RIGHT_PADDING))
                        .thumb(|style| style.bg(foreground.opacity(0.20)).radius(px(999.)))
                        .thumb_hover(|style| style.bg(foreground.opacity(0.40)).radius(px(999.)))
                        .thumb_active(|style| style.bg(foreground.opacity(0.50)).radius(px(999.)))
                }),
        )
    }
}
