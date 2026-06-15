//! Non-blocking dim animator.
//!
//! Holds a target dim value and ramps the current dim toward it over a
//! configurable duration using a chosen curve. The current value is
//! updated each call to `tick(dt)`; the caller is expected to apply
//! the returned multiplier to the LED output.

use crate::gamma::DimCurve;

pub struct DimAnimator {
    from: f32,
    to: f32,
    elapsed_s: f32,
    duration_s: f32,
    curve: DimCurve,
    // When `duration_s == 0` we are in "instant" mode and just hold
    // `to` as the current value.
}

impl DimAnimator {
    pub fn new(initial: f32, curve: DimCurve) -> Self {
        Self {
            from: initial,
            to: initial,
            elapsed_s: 0.0,
            duration_s: 0.0,
            curve,
        }
    }

    pub fn set_target(&mut self, target: f32, duration_s: f32) {
        let target = target.clamp(0.0, 1.0);
        if (target - self.to).abs() < 1e-4 {
            return;
        }
        // Compute the current value at the moment of the new target so
        // the new ramp starts smoothly from where we actually are,
        // not from the old `from`.
        let now = self.current();
        self.from = now;
        self.to = target;
        self.elapsed_s = 0.0;
        self.duration_s = duration_s.max(0.0);
    }

    /// Current dim value in `0..=1`. Multiply with engine brightness.
    pub fn current(&self) -> f32 {
        if self.duration_s <= 0.0 {
            return self.to;
        }
        let t = (self.elapsed_s / self.duration_s).clamp(0.0, 1.0);
        let shaped = self.curve.apply(t);
        self.from + (self.to - self.from) * shaped
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    /// Advance the animator by `dt` seconds. No-op if instant.
    pub fn tick(&mut self, dt: f32) {
        if self.duration_s <= 0.0 {
            return;
        }
        self.elapsed_s = (self.elapsed_s + dt).min(self.duration_s);
    }
}
