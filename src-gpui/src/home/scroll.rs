use gpui::{prelude::*, *};
use gpui_base::{ScrollBounce, ScrollbarHandle};
use gpui_component::{InteractiveElementExt as _, scroll::ScrollableElement};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

const HOME_WHEEL_MULTIPLIER: f32 = 1.25;
const WHEEL_DURATION: Duration = Duration::from_millis(128);

#[derive(Clone, Copy)]
struct WheelAnimation {
    start: Instant,
    from: Pixels,
    target: Pixels,
    initial_slope: Pixels,
}

impl WheelAnimation {
    fn sample(self, now: Instant) -> (Pixels, Pixels) {
        let t =
            now.saturating_duration_since(self.start).as_secs_f32() / WHEEL_DURATION.as_secs_f32();
        if t >= 1. {
            return (self.target, px(0.));
        }

        // Cubic Hermite interpolation in normalized time, with zero final velocity.
        let distance = self.target - self.from;
        let remaining = 1. - t;
        let position = self.from
            + distance * (t * t * (3. - 2. * t))
            + self.initial_slope * (t * remaining * remaining);
        let slope =
            distance * (6. * t * remaining) + self.initial_slope * (remaining * (1. - 3. * t));
        (position, slope)
    }

    fn retarget(
        previous: Option<Self>,
        current: Pixels,
        delta: Pixels,
        range: Pixels,
        now: Instant,
    ) -> Option<Self> {
        let mut from = current;
        let mut base = current;
        let mut slope = px(0.);
        if let Some(animation) = previous {
            let (position, velocity) = animation.sample(now);
            let position = position.clamp(-range, px(0.));
            let target = animation.target.clamp(-range, px(0.));
            if (animation.target - animation.from).signum() == delta.signum() {
                if (target + delta).clamp(-range, px(0.)) == target {
                    return previous;
                }
                from = position;
                base = target;
                slope = velocity;
            }
        }

        let target = (base + delta).clamp(-range, px(0.));
        let distance = target - from;
        if distance == px(0.) {
            return None;
        }
        let slope_limit = distance * 3.;
        Some(Self {
            start: now,
            from,
            target,
            // Bound the starting slope to keep the curve monotone near the edges.
            initial_slope: slope.clamp(slope_limit.min(px(0.)), slope_limit.max(px(0.))),
        })
    }
}

#[derive(Clone, Default)]
struct HomeScroll {
    handle: ScrollHandle,
    wheel: Rc<RefCell<Option<WheelAnimation>>>,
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
        *self.wheel.borrow_mut() = None;
        self.handle.set_offset(offset);
    }

    fn start_drag(&self) {
        *self.wheel.borrow_mut() = None;
    }

    fn queue_wheel(&self, delta: Point<Pixels>) -> bool {
        let mut wheel = self.wheel.borrow_mut();
        *wheel = WheelAnimation::retarget(
            *wheel,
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
        if let Some(animation) = *wheel {
            let range = scroll.handle.max_offset().y;
            let target = animation.target.clamp(-range, px(0.));
            let mut offset = scroll.offset();
            offset.y = animation.sample(Instant::now()).0.clamp(-range, px(0.));
            scroll.handle.set_offset(offset);
            if offset.y == target {
                *wheel = None;
            } else {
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

#[cfg(test)]
mod tests {
    use super::{WHEEL_DURATION, WheelAnimation};
    use gpui::px;
    use std::time::Instant;

    #[test]
    fn wheel_burst_updates_target_without_restarting_velocity() {
        let start = Instant::now();
        let range = px(500.);
        let first = WheelAnimation::retarget(None, px(0.), px(-100.), range, start).unwrap();
        let next_event = start + WHEEL_DURATION / 4;
        let (position, slope) = first.sample(next_event);
        let second =
            WheelAnimation::retarget(Some(first), px(0.), px(-100.), range, next_event).unwrap();

        assert_eq!(second.sample(next_event), (position, slope));
        assert_eq!(
            second.sample(next_event + WHEEL_DURATION),
            (px(-200.), px(0.))
        );
    }

    #[test]
    fn wheel_events_keep_pending_distance_between_frames() {
        let start = Instant::now();
        let range = px(500.);
        let first = WheelAnimation::retarget(None, px(0.), px(-100.), range, start).unwrap();
        let next_event = start + WHEEL_DURATION;
        let second =
            WheelAnimation::retarget(Some(first), px(0.), px(-100.), range, next_event).unwrap();

        assert_eq!(second.sample(next_event), (px(-100.), px(0.)));
        assert_eq!(
            second.sample(next_event + WHEEL_DURATION),
            (px(-200.), px(0.))
        );
    }
}
