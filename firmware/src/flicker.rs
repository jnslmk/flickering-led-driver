//! Layered-noise flicker engine.
//!
//! The engine produces a brightness value in `0..=1` once per call. The
//! caller is responsible for pacing (we never use `delay`); the engine
//! itself is purely stateful: feed it `dt` and it advances.
//!
//! ## Layered noise
//!
//! - **Slow** — one big sine, period 2-10 s. Represents large flame
//!   body movement.
//! - **Medium** — sum of three sines with incommensurate frequencies
//!   (period 0.1-0.5 s). Represents normal flame turbulence.
//! - **Fast** — xorshift32-driven signed noise, scaled by the fast
//!   amount. Adds the micro-jitter of a real filament.
//!
//! ## Rare events
//!
//! A Bernoulli draw per `dt` may start a transient envelope: a flare
//! (bright burst, recovers to baseline) or a dip (sags, then returns).
//! Each event has its own attack and recovery window, the durations
//! are randomised, and the envelope is integrated rather than stepped
//! so transitions are smooth.
//!
//! ## Output range
//!
//! The combined signal is mapped through `min_brightness ..=
//! max_brightness`, then gamma corrected by the caller.

use crate::config::{CurvePoint, EffectConfig, CURVE_POINT_COUNT};
use crate::mode::{Mode, ModeParams};

/// xorshift32 PRNG state. We don't need cryptographic randomness, just
/// non-repeating noise that runs in a few cycles.
#[derive(Clone, Copy)]
struct Rng(u32);

impl Rng {
    fn new(seed: u32) -> Self {
        // xorshift32 needs a non-zero seed.
        Self(seed | 1)
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// Uniform `0..=1`.
    fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 16_777_215.0
    }

    /// Uniform `-1..=1`.
    fn next_signed(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }

    /// Bernoulli draw with the given probability.
    fn chance(&mut self, p: f32) -> bool {
        self.next_f32() < p
    }
}

#[derive(Clone, Copy, Default)]
enum Event {
    #[default]
    None,
    Flare {
        attack_s: f32,
        release_s: f32,
        amp: f32,
        elapsed: f32,
    },
    Dip {
        attack_s: f32,
        release_s: f32,
        depth: f32,
        elapsed: f32,
    },
}

impl Event {
    /// Per-tick envelope contribution. `Flare` is additive (positive
    /// bump); `Dip` is subtractive (negative bump). `elapsed` is
    /// incremented in-place.
    fn tick(&mut self, dt: f32) -> f32 {
        match *self {
            Event::None => 0.0,
            Event::Flare {
                attack_s,
                release_s,
                amp,
                ref mut elapsed,
            } => {
                *elapsed += dt;
                let total = attack_s + release_s;
                if *elapsed >= total {
                    *self = Event::None;
                    return 0.0;
                }
                let v = if *elapsed < attack_s {
                    // smooth ramp up: 1 - cos(x*pi/2)^2
                    let x = *elapsed / attack_s;
                    let s = libm_sinf(x * core::f32::consts::FRAC_PI_2);
                    s * s
                } else {
                    // smooth release
                    let x = (*elapsed - attack_s) / release_s;
                    let s = libm_cosf(x * core::f32::consts::FRAC_PI_2);
                    s * s
                };
                v * amp
            }
            Event::Dip {
                attack_s,
                release_s,
                depth,
                ref mut elapsed,
            } => {
                *elapsed += dt;
                let total = attack_s + release_s;
                if *elapsed >= total {
                    *self = Event::None;
                    return 0.0;
                }
                let v = if *elapsed < attack_s {
                    let x = *elapsed / attack_s;
                    let s = libm_sinf(x * core::f32::consts::FRAC_PI_2);
                    s * s
                } else {
                    let x = (*elapsed - attack_s) / release_s;
                    let s = libm_cosf(x * core::f32::consts::FRAC_PI_2);
                    s * s
                };
                -v * depth
            }
        }
    }
}

pub struct Flicker {
    mode: Mode,
    params: ModeParams,
    speed: f32,
    amplitude: f32,
    timing_scale: f32,
    curve: [CurvePoint; CURVE_POINT_COUNT],
    rng: Rng,
    phase_slow: f32,
    phase_med: f32,
    phase_fast: f32,
    event: Event,
    // Cached sin values for the medium band: three partials with
    // different periods and offsets so the sum never visibly repeats.
    med_offset_2: f32,
    med_offset_3: f32,
    med_period_2: f32,
    med_period_3: f32,
}

impl Flicker {
    pub fn new(mode: Mode, seed: u32) -> Self {
        let mut s = Self {
            mode,
            params: ModeParams::for_mode(mode),
            speed: 1.0,
            amplitude: 1.0,
            timing_scale: 1.0,
            curve: EffectConfig::preset(mode).curve,
            rng: Rng::new(seed),
            phase_slow: 0.0,
            phase_med: 0.0,
            phase_fast: 0.0,
            event: Event::None,
            med_offset_2: 0.0,
            med_offset_3: 0.0,
            med_period_2: 0.0,
            med_period_3: 0.0,
        };
        s.reseed_medians();
        s
    }

    pub fn set_mode(&mut self, mode: Mode) {
        if self.mode != mode {
            self.mode = mode;
            self.params = ModeParams::for_mode(mode);
            self.speed = 1.0;
            self.amplitude = 1.0;
            self.timing_scale = 1.0;
            self.curve = EffectConfig::preset(mode).curve;
            self.reseed_medians();
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn set_effect_config(&mut self, mut config: EffectConfig) {
        config.sanitize();
        let mode_changed = self.mode != config.mode;
        self.mode = config.mode;
        self.params = config.params;
        self.speed = config.speed;
        self.amplitude = config.amplitude;
        self.timing_scale = config.timing_scale;
        self.curve = config.curve;
        if mode_changed {
            self.reseed_medians();
        }
    }

    fn params(&self) -> ModeParams {
        self.params
    }

    fn reseed_medians(&mut self) {
        // Pick the two extra medium-band periods at random but biased
        // toward the main period so they read as one turbulent
        // component, not three independent signals.
        let p = self.params().med_period_s;
        self.med_period_2 = p * (0.45 + self.rng.next_f32() * 0.6); // 0.45..1.05x
        self.med_period_3 = p * (0.35 + self.rng.next_f32() * 0.8); // 0.35..1.15x
        self.med_offset_2 = self.rng.next_f32() * core::f32::consts::TAU;
        self.med_offset_3 = self.rng.next_f32() * core::f32::consts::TAU;
    }

    /// Advance the engine by `dt` seconds and return the next linear
    /// brightness value in `0..=1`. The value is **not** gamma
    /// corrected; the caller applies that.
    pub fn tick(&mut self, dt: f32) -> f32 {
        let p = self.params();
        let dt = dt * self.speed;
        let timing_scale = self.timing_scale.max(0.001);

        // Advance the slow and medium oscillators.
        self.phase_slow += core::f32::consts::TAU * dt / (p.slow_period_s * timing_scale);
        self.phase_med += core::f32::consts::TAU * dt / (p.med_period_s * timing_scale);

        // Rare events are independent of the slow oscillator. The fast
        // band is sampled as noise per tick instead of being a
        // sustained sinusoid; this is the cheapest way to get good
        // micro-jitter.
        if matches!(self.event, Event::None) {
            let flare_p = (p.flare_per_s * dt / timing_scale).clamp(0.0, 1.0);
            let dip_p = (p.dip_per_s * dt / timing_scale).clamp(0.0, 1.0);
            if self.rng.chance(flare_p) {
                self.event = Event::Flare {
                    attack_s: (0.05 + self.rng.next_f32() * 0.10) * timing_scale,
                    release_s: (0.30 + self.rng.next_f32() * 0.80) * timing_scale,
                    amp: p.flare_amplitude * self.amplitude * (0.6 + self.rng.next_f32() * 0.8),
                    elapsed: 0.0,
                };
            } else if self.rng.chance(dip_p) {
                self.event = Event::Dip {
                    attack_s: (0.04 + self.rng.next_f32() * 0.10) * timing_scale,
                    release_s: (0.30 + self.rng.next_f32() * 0.80) * timing_scale,
                    depth: p.dip_depth * self.amplitude * (0.6 + self.rng.next_f32() * 0.8),
                    elapsed: 0.0,
                };
            }
        }

        let event_delta = self.event.tick(dt);

        // Steady mode short-circuits to the midpoint of the configured
        // range. We still need to consume dt-equivalent state to keep
        // oscillators from drifting on a future mode change, but the
        // output ignores them.
        if matches!(self.mode, Mode::Steady) {
            return (p.min_brightness + p.max_brightness) * 0.5;
        }

        if matches!(self.mode, Mode::CurveEditor) {
            let phase = (self.phase_slow / core::f32::consts::TAU) % 1.0;
            let envelope = sample_curve(&self.curve, phase);
            let sparkle = self.rng.next_signed() * p.fast_amount * self.amplitude;
            let v = (envelope + event_delta + sparkle).clamp(0.0, 1.0);
            let out = p.min_brightness + (p.max_brightness - p.min_brightness) * v;
            return out.clamp(0.0, 1.0);
        }

        // Slow band: half-wave sine biased to 0..1.
        let slow = 0.5 + 0.5 * libm_sinf(self.phase_slow);

        // Medium band: fundamental + two detuned partials. `phase_med`
        // advances at 2π / med_period_s; we scale it by
        // med_period_s / med_period_N to retarget each partial's
        // period without spinning up new state. The leading
        // `med_offset_*` term (already in radians) shifts each
        // partial's phase so the three signals never line up.
        let m1 = libm_sinf(self.phase_med);
        let m2 =
            libm_sinf(self.med_offset_2 + self.phase_med * (p.med_period_s / self.med_period_2));
        let m3 =
            libm_sinf(self.med_offset_3 + self.phase_med * (p.med_period_s / self.med_period_3));
        let med = m1 + 0.3 * m2 + 0.15 * m3;

        // Fast band: PRNG noise. Advance the phase counter so the
        // period can be re-tuned without jumping; even if unused, it's
        // tiny.
        self.phase_fast += core::f32::consts::TAU * dt / (p.fast_period_s * timing_scale);
        let fast = self.rng.next_signed();

        // Sum, normalised so the sum of amplitudes is roughly bounded
        // by [-1, 1] then offset to [0, 1].
        let sum =
            self.amplitude * (p.slow_amount * slow + p.med_amount * med + p.fast_amount * fast);
        let centred = (sum + 0.0).clamp(-1.0, 1.0);
        let mut v = 0.5 + 0.5 * centred + event_delta;
        v = v.clamp(0.0, 1.0);

        // Map into the configured brightness window. Linear interp.
        let out = p.min_brightness + (p.max_brightness - p.min_brightness) * v;
        out.clamp(0.0, 1.0)
    }
}
// ---- libm shims ------------------------------------------------------
// We always go through `libm` so the lib builds identically on the
// device (no_std) and the host (cargo test). The compiler will inline
// the libm `sinf` / `cosf` just as well as it would inline the std
// `f32::sin`; the cost difference is a couple of ns and isn't worth
// the cfg gymnastics.

#[inline(always)]
fn libm_sinf(x: f32) -> f32 {
    libm::sinf(x)
}

#[inline(always)]
fn libm_cosf(x: f32) -> f32 {
    libm::cosf(x)
}

fn sample_curve(points: &[CurvePoint; CURVE_POINT_COUNT], x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let mut i = 1;
    while i < CURVE_POINT_COUNT {
        let a = points[i - 1];
        let b = points[i];
        if x <= b.t {
            let span = (b.t - a.t).max(0.0001);
            let u = ((x - a.t) / span).clamp(0.0, 1.0);
            let smooth = u * u * (3.0 - 2.0 * u);
            return a.v + (b.v - a.v) * smooth;
        }
        i += 1;
    }
    points[CURVE_POINT_COUNT - 1].v
}
