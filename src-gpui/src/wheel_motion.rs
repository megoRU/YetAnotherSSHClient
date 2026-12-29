use gpui::{Pixels, px};
use std::time::{Duration, Instant};

const WHEEL_DURATION: Duration = Duration::from_millis(128);

struct WheelStep {
    start: Instant,
    distance: Pixels,
}

#[derive(Default)]
pub(crate) struct WheelMotion {
    steps: Vec<WheelStep>,
    remaining: Pixels,
}

impl WheelMotion {
    pub(crate) fn active(&self) -> bool {
        !self.steps.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.steps.clear();
        self.remaining = px(0.);
    }

    pub(crate) fn push(&mut self, current: Pixels, delta: Pixels, range: Pixels, now: Instant) {
        if self.remaining.signum() != delta.signum() {
            self.clear();
        }
        let target = current + self.remaining;
        let distance = (target + delta).clamp(-range, px(0.)) - target;
        if distance != px(0.) {
            self.steps.push(WheelStep {
                start: now,
                distance,
            });
            self.remaining += distance;
        }
    }

    pub(crate) fn advance(&mut self, current: Pixels, range: Pixels, now: Instant) -> Pixels {
        // Каждый шаг заканчивается в свой срок. Новые события не продлевают
        // предыдущие, даже если между кадрами изменилось содержимое.
        let target = current + self.remaining;
        let mut remaining = px(0.);
        self.steps.retain(|step| {
            let elapsed = now.saturating_duration_since(step.start);
            if elapsed >= WHEEL_DURATION {
                return false;
            }
            // Smoothstep даёт нулевую скорость в начале и конце каждого шага.
            let t = 1. - elapsed.as_secs_f32() / WHEEL_DURATION.as_secs_f32();
            remaining += step.distance * (t * t * (3. - 2. * t));
            true
        });
        self.remaining = remaining;
        (target - remaining).clamp(-range, px(0.))
    }
}

#[cfg(test)]
mod tests {
    use super::{WHEEL_DURATION, WheelMotion};
    use gpui::px;
    use std::time::Instant;

    #[test]
    fn wheel_accelerates_and_brakes_symmetrically() {
        let mut wheel = WheelMotion::default();
        let start = Instant::now();
        let range = px(500.);
        wheel.push(px(0.), px(-128.), range, start);
        let mut current = px(0.);
        for (frame, expected) in [(1, -5.5), (4, -64.), (7, -122.5), (8, -128.)] {
            current = wheel.advance(current, range, start + WHEEL_DURATION / 8 * frame);
            assert_eq!(current, px(expected));
        }
        assert!(!wheel.active());
    }

    #[test]
    fn overlapping_steps_slow_down_and_finish_on_time() {
        let mut wheel = WheelMotion::default();
        let start = Instant::now();
        let half = WHEEL_DURATION / 2;
        let range = px(500.);
        wheel.push(px(0.), px(-100.), range, start);
        let first = wheel.advance(px(0.), range, start + half);
        assert_eq!(first, px(-50.));
        wheel.push(first, px(-100.), range, start + half);
        let next = wheel.advance(first, range, start + WHEEL_DURATION);
        assert_eq!(next, px(-150.));
        let end = wheel.advance(next, range, start + half + WHEEL_DURATION);
        assert_eq!(end, px(-200.));
        assert!(!wheel.active());
        assert_eq!(wheel.advance(end, range, start + WHEEL_DURATION * 2), end);
    }

    #[test]
    fn reversal_discards_unfinished_motion_and_respects_history_limits() {
        let mut wheel = WheelMotion::default();
        let start = Instant::now();
        let range = px(80.);
        wheel.push(px(0.), px(-200.), range, start);
        let reverse = start + WHEEL_DURATION / 2;
        let current = wheel.advance(px(0.), range, reverse);
        assert_eq!(current, px(-40.));
        wheel.push(current, px(20.), range, reverse);
        assert_eq!(wheel.advance(current, range, reverse), current);
        assert_eq!(
            wheel.advance(current, range, reverse + WHEEL_DURATION),
            px(-20.)
        );
    }
}
