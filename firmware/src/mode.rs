//! Mode presets — each mode picks its own layered-noise parameters, dim
//! bounds, and rare-event probabilities.

use core::fmt;

/// Available lamp modes. The numeric value is what gets persisted in
/// flash, so do not reorder existing entries.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[repr(u8)]
pub enum Mode {
    #[default]
    Candle = 0,
    OilLamp = 1,
    Fireplace = 2,
    Crystal = 3,
    Steady = 4,
}

impl Mode {
    pub const COUNT: usize = 5;

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Candle),
            1 => Some(Self::OilLamp),
            2 => Some(Self::Fireplace),
            3 => Some(Self::Crystal),
            4 => Some(Self::Steady),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        let n = self as u8 + 1;
        Self::from_u8(n % Self::COUNT as u8).unwrap_or(Self::Candle)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Candle => "Candle",
            Self::OilLamp => "Oil Lamp",
            Self::Fireplace => "Fireplace",
            Self::Crystal => "Crystal",
            Self::Steady => "Steady",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Per-mode parameters. All amplitudes are normalised to `0..1`.
#[derive(Clone, Copy)]
pub struct ModeParams {
    pub min_brightness: f32,
    pub max_brightness: f32,

    pub slow_period_s: f32,
    pub med_period_s: f32,
    pub fast_period_s: f32,

    pub slow_amount: f32,
    pub med_amount: f32,
    pub fast_amount: f32,

    pub flare_per_s: f32,
    pub dip_per_s: f32,

    pub flare_amplitude: f32,
    pub dip_depth: f32,
}

impl ModeParams {
    pub const fn for_mode(m: Mode) -> Self {
        match m {
            Mode::Candle => Self {
                min_brightness: 0.40,
                max_brightness: 1.00,
                slow_period_s: 4.0,
                med_period_s: 0.18,
                fast_period_s: 0.030,
                slow_amount: 0.30,
                med_amount: 0.20,
                fast_amount: 0.05,
                flare_per_s: 0.10,
                dip_per_s: 0.20,
                flare_amplitude: 0.18,
                dip_depth: 0.18,
            },
            Mode::OilLamp => Self {
                // More restrained, slower, deeper hues.
                min_brightness: 0.45,
                max_brightness: 0.90,
                slow_period_s: 7.0,
                med_period_s: 0.30,
                fast_period_s: 0.040,
                slow_amount: 0.18,
                med_amount: 0.10,
                fast_amount: 0.03,
                flare_per_s: 0.04,
                dip_per_s: 0.12,
                flare_amplitude: 0.10,
                dip_depth: 0.12,
            },
            Mode::Fireplace => Self {
                // Aggressive, larger excursions, more frequent flares.
                min_brightness: 0.35,
                max_brightness: 1.00,
                slow_period_s: 2.5,
                med_period_s: 0.12,
                fast_period_s: 0.022,
                slow_amount: 0.40,
                med_amount: 0.30,
                fast_amount: 0.08,
                flare_per_s: 0.30,
                dip_per_s: 0.40,
                flare_amplitude: 0.30,
                dip_depth: 0.25,
            },
            Mode::Crystal => Self {
                // Slow ethereal pulse, long quiet periods, gentle flares.
                min_brightness: 0.45,
                max_brightness: 0.95,
                slow_period_s: 9.0,
                med_period_s: 0.45,
                fast_period_s: 0.045,
                slow_amount: 0.35,
                med_amount: 0.10,
                fast_amount: 0.04,
                flare_per_s: 0.06,
                dip_per_s: 0.10,
                flare_amplitude: 0.22,
                dip_depth: 0.10,
            },
            Mode::Steady => Self {
                // No flicker: engine output is constant.
                min_brightness: 0.70,
                max_brightness: 0.70,
                slow_period_s: 1.0,
                med_period_s: 1.0,
                fast_period_s: 1.0,
                slow_amount: 0.0,
                med_amount: 0.0,
                fast_amount: 0.0,
                flare_per_s: 0.0,
                dip_per_s: 0.0,
                flare_amplitude: 0.0,
                dip_depth: 0.0,
            },
        }
    }
}
