// Adapted for YASSH from Blyam's GPUI wheel animation.
use crate::{Pixels, px};
use std::time::Instant;

/// Frame-rate independent animation for a mouse wheel's discrete steps.
/// Precise pixel input should be applied directly by the caller.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollMotion {
    remaining: Pixels,
    last_frame: Option<Instant>,
}

impl ScrollMotion {
    /// Add movement to the existing destination, reversing immediately when needed.
    pub fn push(&mut self, current: Pixels, delta: Pixels, range: Pixels, now: Instant) {
        if delta == px(0.) {
            return;
        }
        if self.remaining.signum() != delta.signum() {
            self.remaining = px(0.);
        }
        self.remaining = (current + self.remaining + delta).clamp(-range, px(0.)) - current;
        if self.remaining == px(0.) {
            self.last_frame = None;
        } else {
            self.last_frame.get_or_insert(now);
        }
    }

    /// Whether there is more wheel movement to display.
    pub fn active(&self) -> bool {
        self.last_frame.is_some()
    }

    /// Return the next offset, using the current position and range so measuring
    /// newly visible content does not discard the outstanding wheel movement.
    pub fn advance(&mut self, current: Pixels, range: Pixels, now: Instant) -> Pixels {
        let Some(last_frame) = self.last_frame else {
            return current;
        };
        let target = (current + self.remaining).clamp(-range, px(0.));
        let elapsed = now.saturating_duration_since(last_frame).as_secs_f32();
        let remaining = (target - current) * (-elapsed / 0.060).exp();
        if remaining.abs() < px(0.5) {
            *self = Self::default();
            return target;
        }
        let next = target - remaining;
        self.remaining = target - next;
        // On very long lists a single high-refresh step may round back to
        // the current f32 offset. Keep accumulating time until it moves.
        if next != current {
            self.last_frame = Some(now);
        }
        next
    }
}
