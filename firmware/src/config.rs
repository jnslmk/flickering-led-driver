//! Runtime configuration shared by firmware and the web UI.
//!
//! Values are intentionally fixed-size and `no_std` friendly so they can be
//! persisted to flash and edited from a tiny HTTP API without heap allocation.

use core::fmt::{self, Write as _};

use heapless::String;

use crate::mode::{Mode, ModeParams};

pub const HOSTNAME_MAX_LEN: usize = 32;
pub const WIFI_MAX_LEN: usize = 32;
pub const CURVE_POINT_COUNT: usize = 8;

pub const DEFAULT_WIFI_SSID: &str = match option_env!("LAMP_WIFI_SSID") {
    Some(v) => v,
    None => "casino",
};
pub const DEFAULT_WIFI_PASSWORD: &str = match option_env!("LAMP_WIFI_PASSWORD") {
    Some(v) => v,
    None => "casino0805",
};
pub const DEFAULT_HOSTNAME: &str = match option_env!("LAMP_HOSTNAME") {
    Some(v) => v,
    None => "filament-lamp",
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CurvePoint {
    pub t: f32,
    pub v: f32,
}

impl CurvePoint {
    pub const fn new(t: f32, v: f32) -> Self {
        Self { t, v }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CurvePreset {
    WarmBreath,
    SlowHeartbeat,
    CasinoNeon,
}

impl CurvePreset {
    pub const fn name(self) -> &'static str {
        match self {
            Self::WarmBreath => "Warm breath",
            Self::SlowHeartbeat => "Slow heartbeat",
            Self::CasinoNeon => "Casino neon",
        }
    }

    pub const fn points(self) -> [CurvePoint; CURVE_POINT_COUNT] {
        match self {
            Self::WarmBreath => [
                CurvePoint::new(0.00, 0.16),
                CurvePoint::new(0.12, 0.22),
                CurvePoint::new(0.28, 0.58),
                CurvePoint::new(0.44, 0.95),
                CurvePoint::new(0.58, 0.78),
                CurvePoint::new(0.74, 0.40),
                CurvePoint::new(0.88, 0.20),
                CurvePoint::new(1.00, 0.16),
            ],
            Self::SlowHeartbeat => [
                CurvePoint::new(0.00, 0.10),
                CurvePoint::new(0.10, 0.14),
                CurvePoint::new(0.20, 0.88),
                CurvePoint::new(0.28, 0.28),
                CurvePoint::new(0.38, 0.72),
                CurvePoint::new(0.52, 0.18),
                CurvePoint::new(0.78, 0.12),
                CurvePoint::new(1.00, 0.10),
            ],
            Self::CasinoNeon => [
                CurvePoint::new(0.00, 0.18),
                CurvePoint::new(0.08, 1.00),
                CurvePoint::new(0.16, 0.32),
                CurvePoint::new(0.24, 0.90),
                CurvePoint::new(0.36, 0.42),
                CurvePoint::new(0.58, 0.70),
                CurvePoint::new(0.82, 0.26),
                CurvePoint::new(1.00, 0.18),
            ],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct EffectConfig {
    pub mode: Mode,
    pub params: ModeParams,
    pub speed: f32,
    pub amplitude: f32,
    pub timing_scale: f32,
    pub curve: [CurvePoint; CURVE_POINT_COUNT],
}

impl EffectConfig {
    pub const fn preset(mode: Mode) -> Self {
        Self {
            mode,
            params: ModeParams::for_mode(mode),
            speed: 1.0,
            amplitude: 1.0,
            timing_scale: 1.0,
            curve: CurvePreset::CasinoNeon.points(),
        }
    }

    pub fn sanitize(&mut self) {
        self.speed = self.speed.clamp(0.05, 5.0);
        self.amplitude = self.amplitude.clamp(0.0, 2.0);
        self.timing_scale = self.timing_scale.clamp(0.1, 10.0);
        self.params.sanitize();
        let mut last_t = 0.0;
        for (i, p) in self.curve.iter_mut().enumerate() {
            p.t = p.t.clamp(0.0, 1.0);
            p.v = p.v.clamp(0.0, 1.0);
            if i == 0 {
                p.t = 0.0;
            } else if i == CURVE_POINT_COUNT - 1 {
                p.t = 1.0;
            } else if p.t < last_t {
                p.t = last_t;
            }
            last_t = p.t;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyncRole {
    Standalone,
    Main,
    Follower,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LampConfig {
    pub hostname: [u8; HOSTNAME_MAX_LEN],
    pub wifi_ssid: [u8; WIFI_MAX_LEN],
    pub wifi_password: [u8; WIFI_MAX_LEN],
    pub sync_role: SyncRole,
    pub effect: EffectConfig,
}

impl Default for LampConfig {
    fn default() -> Self {
        let mut cfg = Self {
            hostname: [0; HOSTNAME_MAX_LEN],
            wifi_ssid: [0; WIFI_MAX_LEN],
            wifi_password: [0; WIFI_MAX_LEN],
            sync_role: SyncRole::Standalone,
            effect: EffectConfig::preset(Mode::default()),
        };
        copy_ascii(DEFAULT_HOSTNAME, &mut cfg.hostname);
        copy_ascii(DEFAULT_WIFI_SSID, &mut cfg.wifi_ssid);
        copy_ascii(DEFAULT_WIFI_PASSWORD, &mut cfg.wifi_password);
        cfg
    }
}

impl LampConfig {
    pub fn hostname_str(&self) -> &str {
        read_ascii(&self.hostname)
    }

    pub fn ssid_str(&self) -> &str {
        read_ascii(&self.wifi_ssid)
    }

    pub fn password_str(&self) -> &str {
        read_ascii(&self.wifi_password)
    }
}

pub fn copy_ascii(src: &str, dst: &mut [u8]) {
    dst.fill(0);
    for (out, byte) in dst.iter_mut().zip(src.bytes()) {
        if byte == 0 {
            break;
        }
        *out = if byte.is_ascii() { byte } else { b'?' };
    }
}

fn read_ascii(bytes: &[u8]) -> &str {
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..len]).unwrap_or("")
}

/// Write a JSON string literal with the standard escape sequences.
pub fn write_json_string(out: &mut impl fmt::Write, value: &str) -> fmt::Result {
    out.write_char('"')?;
    for ch in value.chars() {
        match ch {
            '"' => out.write_str("\\\"")?,
            '\\' => out.write_str("\\\\")?,
            '\u{08}' => out.write_str("\\b")?,
            '\u{0C}' => out.write_str("\\f")?,
            '\n' => out.write_str("\\n")?,
            '\r' => out.write_str("\\r")?,
            '\t' => out.write_str("\\t")?,
            c if c.is_control() => write!(out, "\\u{:04x}", c as u32)?,
            c => out.write_char(c)?,
        }
    }
    out.write_char('"')
}

/// Extract and unescape a JSON string field from a flat object body.
pub fn extract_json_string<const N: usize>(body: &str, key: &str) -> Option<String<N>> {
    let mut pat = String::<32>::new();
    let _ = write!(&mut pat, "\"{}\":", key);
    let start = body.find(pat.as_str())? + pat.len();
    let bytes = body.as_bytes();
    let mut i = start;
    while bytes.get(i).copied()?.is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i).copied()? != b'"' {
        return None;
    }
    i += 1;

    let mut out = String::<N>::new();
    while i < body.len() {
        let slice = &body[i..];
        let ch = slice.chars().next()?;
        if ch == '"' {
            return Some(out);
        }
        if ch == '\\' {
            i += 1;
            let esc = body[i..].chars().next()?;
            match esc {
                '"' => out.push('"').ok()?,
                '\\' => out.push('\\').ok()?,
                '/' => out.push('/').ok()?,
                'b' => out.push('\u{08}').ok()?,
                'f' => out.push('\u{0C}').ok()?,
                'n' => out.push('\n').ok()?,
                'r' => out.push('\r').ok()?,
                't' => out.push('\t').ok()?,
                'u' => {
                    let hex = body.get(i + 1..i + 5)?;
                    let value = u16::from_str_radix(hex, 16).ok()?;
                    let c = core::char::from_u32(value as u32)?;
                    out.push(c).ok()?;
                    i += 4;
                }
                _ => return None,
            }
            i += esc.len_utf8();
            continue;
        }
        if ch.is_control() {
            return None;
        }
        out.push(ch).ok()?;
        i += ch.len_utf8();
    }
    None
}
