use crate::wheel_motion::WheelMotion;
use gpui::{prelude::*, *};
use gpui_base::{ScrollBounce, ScrollbarHandle};
use gpui_component::{InteractiveElementExt as _, scroll::ScrollableElement};
use std::{cell::RefCell, rc::Rc, time::Instant};

const HOME_WHEEL_MULTIPLIER: f32 = 1.25;

#[derive(Clone, Default)]
struct HomeScroll {
    handle: ScrollHandle,
    wheel: Rc<RefCell<WheelMotion>>,
}

impl ScrollbarHandle for HomeScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.handle.bounds()
    }

    fn content_size(&self) -> Size<Pixels> {
        self.handle.content_size()
    }

    fn offset(&self) -> Point<Pixels> {
        self.handle.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        // Тачпад, ползунок и переход по фокусу сразу перехватывают прокрутку.
        self.wheel.borrow_mut().clear();
        self.handle.set_offset(offset);
    }

    fn start_drag(&self) {
        self.wheel.borrow_mut().clear();
    }

    fn queue_wheel(&self, delta: Point<Pixels>) -> bool {
        self.wheel.borrow_mut().push(
            self.offset().y,
            delta.y * HOME_WHEEL_MULTIPLIER,
            self.handle.max_offset().y,
            Instant::now(),
        );
        true
    }
}

pub(super) fn server_list(content: Div, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let scroll = window
        .use_keyed_state("home-scroll", cx, |_, _| HomeScroll::default())
        .read(cx)
        .clone();
    {
        let mut wheel = scroll.wheel.borrow_mut();
        if wheel.active() {
            let mut offset = scroll.offset();
            offset.y = wheel.advance(offset.y, scroll.handle.max_offset().y, Instant::now());
            scroll.handle.set_offset(offset);
            if wheel.active() {
                window.request_animation_frame();
            }
        }
    }
    let area = div()
        .id("home-area")
        .size_full()
        .flex()
        .flex_col()
        .track_scroll(&scroll.handle)
        .overflow_y_scroll()
        .lock_scroll_axis()
        .child(div().w_full().min_h_full().flex_none().child(content));
    div()
        .id("home")
        .size_full()
        .relative()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(ScrollBounce::new("home-bounce", &scroll, area))
        .vertical_scrollbar(&scroll)
}
