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
    CurveEditor = 5,
}

impl Mode {
    pub const COUNT: usize = 6;

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Candle),
            1 => Some(Self::OilLamp),
            2 => Some(Self::Fireplace),
            3 => Some(Self::Crystal),
            4 => Some(Self::Steady),
            5 => Some(Self::CurveEditor),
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
            Self::CurveEditor => "Curve Editor",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Per-mode parameters. All amplitudes are normalised to `0..1`.
#[derive(Clone, Copy, PartialEq, Debug)]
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
            Mode::CurveEditor => Self {
                // Web-editable pink filament pulse. The default shape is
                // mild; the curve editor supplies the larger envelope.
                min_brightness: 0.18,
                max_brightness: 1.00,
                slow_period_s: 3.2,
                med_period_s: 0.22,
                fast_period_s: 0.035,
                slow_amount: 0.16,
                med_amount: 0.10,
                fast_amount: 0.02,
                flare_per_s: 0.05,
                dip_per_s: 0.08,
                flare_amplitude: 0.12,
                dip_depth: 0.08,
            },
        }
    }

    pub fn sanitize(&mut self) {
        self.min_brightness = self.min_brightness.clamp(0.0, 1.0);
        self.max_brightness = self.max_brightness.clamp(0.0, 1.0);
        if self.max_brightness < self.min_brightness {
            core::mem::swap(&mut self.min_brightness, &mut self.max_brightness);
        }
        self.slow_period_s = self.slow_period_s.clamp(0.05, 60.0);
        self.med_period_s = self.med_period_s.clamp(0.02, 10.0);
        self.fast_period_s = self.fast_period_s.clamp(0.005, 2.0);
        self.slow_amount = self.slow_amount.clamp(0.0, 1.0);
        self.med_amount = self.med_amount.clamp(0.0, 1.0);
        self.fast_amount = self.fast_amount.clamp(0.0, 1.0);
        self.flare_per_s = self.flare_per_s.clamp(0.0, 10.0);
        self.dip_per_s = self.dip_per_s.clamp(0.0, 10.0);
        self.flare_amplitude = self.flare_amplitude.clamp(0.0, 1.0);
        self.dip_depth = self.dip_depth.clamp(0.0, 1.0);
    }
}
