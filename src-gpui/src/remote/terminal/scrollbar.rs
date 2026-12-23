use super::*;
use gpui_base::{Scrollbar, ScrollbarHandle, ScrollbarMode};

#[derive(Clone)]
struct HistoryScroll {
    viewport: Bounds<Pixels>,
    line_height: Pixels,
    history: i32,
    displayed: i32,
    pending: Rc<Cell<Option<i32>>>,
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
        let displayed = self.pending.get().unwrap_or(self.displayed);
        point(px(0.), self.line_height * (displayed - self.history) as f32)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        // GPUI measures from the top in pixels. Alacritty measures from the bottom in rows.
        // The scrollbar invalidates the view after this call so it can apply the request.
        let from_top = (-offset.y / self.line_height).round() as i32;
        self.pending
            .set(Some(self.history - from_top.clamp(0, self.history)));
    }
}

impl Terminal {
    pub(super) fn apply_scrollbar_offset(&mut self) {
        if let Some(offset) = self.pending_scrollbar_offset.take() {
            let displayed = self.term.grid().display_offset() as i32;
            if offset != displayed {
                self.term.scroll_display(Scroll::Delta(offset - displayed));
                self.hovered_link = None;
            }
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
            displayed: self.term.grid().display_offset() as i32,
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
