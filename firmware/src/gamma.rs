//! Gamma correction and dim curves.
//!
//! The constant-current driver linearises current but human perception of
//! brightness is roughly logarithmic. We apply a steep curve so that
//! the noise variation reads as a real change in intensity at low
//! brightness, which is exactly what a candle or filament looks like.

/// Final gamma applied to the linear brightness value before it leaves
/// the engine. Picked high (2.8) to bias the dynamic range into the
/// dimmer region where filament flicker looks most natural.
pub const GAMMA: f32 = 2.8;

/// Apply gamma to a normalised brightness value.
///
/// `x` must be in `0..=1`. Returns a value in `0..=1`.
pub fn gamma(x: f32) -> f32 {
    let c = x.clamp(0.0, 1.0);
    libm_powf(c, GAMMA)
}
/// `powf` via libm so the same code runs in the no_std firmware and
/// in the host unit tests.
#[inline(always)]
fn libm_powf(x: f32, y: f32) -> f32 {
    libm::powf(x, y)
}

/// Dim curve families selectable at compile time.
#[derive(Clone, Copy, Default, Debug)]
pub enum DimCurve {
    /// `y = x` — perceptually linear (1:1 with brightness).
    Linear,
    /// `y = x^2` — bright end stays bright, low end darkens. Good for
    /// candle fade-in / fade-out.
    Quadratic,
    /// `y = x^3` — even steeper low-end rolloff.
    Cubic,
    /// Smooth-step S-curve, symmetric ease in / ease out.
    #[default]
    EaseInOut,
}

impl DimCurve {
    /// Apply the curve to a `0..=1` dim value, returning a new `0..=1`
    /// value to multiply brightness by.
    pub fn apply(self, x: f32) -> f32 {
        let c = x.clamp(0.0, 1.0);
        match self {
            Self::Linear => c,
            Self::Quadratic => c * c,
            Self::Cubic => c * c * c,
            Self::EaseInOut => {
                // Hermite smoothstep: 3x^2 - 2x^3
                c * c * (3.0 - 2.0 * c)
            }
        }
    }
}
