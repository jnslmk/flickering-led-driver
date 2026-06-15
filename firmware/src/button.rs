//! Debounced button input with short / long / double-tap classification.
//!
//! Active-low input (the ESP32-C3 dev board's BOOT button on GPIO9 is
//! pulled up and pulled to GND on press). The debouncer uses a simple
//! time-based filter: the input must hold its value for
//! `DEBOUNCE_MS` before the state changes.

use esp_hal::gpio::Input;

/// Press classification emitted by the debouncer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Short,
    Long,
    DoubleShort,
}

const DEBOUNCE_MS: u32 = 25;
const LONG_PRESS_MS: u32 = 600;
const DOUBLE_TAP_MS: u32 = 350;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Raw {
    Released,
    Pressed,
}

pub struct Button {
    pin: Input<'static>,
    raw: Raw,
    raw_since_ms: u32,
    pressed_at_ms: Option<u32>,
    last_short_ms: Option<u32>,
    now_ms: u32,
}

impl Button {
    pub fn new(pin: Input<'static>) -> Self {
        Self {
            pin,
            raw: Raw::Released,
            raw_since_ms: 0,
            pressed_at_ms: None,
            last_short_ms: None,
            now_ms: 0,
        }
    }

    /// Call once per main-loop tick. `dt_ms` is the wall time since
    /// the last call; the caller is also responsible for letting us
    /// know when `dt_ms` worth of time has elapsed (we just integrate
    /// it for the timeout thresholds).
    pub fn tick(&mut self, dt_ms: u32) -> Option<Press> {
        self.now_ms = self.now_ms.wrapping_add(dt_ms);
        let is_pressed = self.pin.is_low();

        // Debounce: only accept a change if the raw reading has held
        // for DEBOUNCE_MS.
        let prev_raw = self.raw;
        let target = if is_pressed {
            Raw::Pressed
        } else {
            Raw::Released
        };
        if target != self.raw {
            if self.raw_since_ms == 0 {
                self.raw_since_ms = dt_ms;
            } else {
                self.raw_since_ms += dt_ms;
                if self.raw_since_ms >= DEBOUNCE_MS {
                    self.raw = target;
                    self.raw_since_ms = 0;
                }
            }
        } else {
            self.raw_since_ms = 0;
        }

        // Press event: debounced rising edge (released -> pressed).
        let just_pressed = prev_raw == Raw::Released && self.raw == Raw::Pressed;
        if just_pressed {
            self.pressed_at_ms = Some(self.now_ms);
        }

        // Release event: debounced falling edge.
        let just_released = prev_raw == Raw::Pressed && self.raw == Raw::Released;
        if just_released {
            let Some(pressed_at) = self.pressed_at_ms.take() else {
                return None;
            };
            let held = self.now_ms.wrapping_sub(pressed_at);
            if held >= LONG_PRESS_MS {
                return Some(Press::Long);
            }
            // Short press. Was there a recent short? If yes and the
            // gap is short enough, emit a double-tap.
            if let Some(prev) = self.last_short_ms {
                let gap = self.now_ms.wrapping_sub(prev);
                self.last_short_ms = None;
                if gap <= DOUBLE_TAP_MS {
                    return Some(Press::DoubleShort);
                }
            }
            self.last_short_ms = Some(self.now_ms);
            return Some(Press::Short);
        }

        // Long press while still held.
        if self.raw == Raw::Pressed {
            let Some(pressed_at) = self.pressed_at_ms else {
                return None;
            };
            let held = self.now_ms.wrapping_sub(pressed_at);
            if held >= LONG_PRESS_MS {
                // Consume the press so we don't re-emit on release.
                self.pressed_at_ms = None;
                return Some(Press::Long);
            }
        }

        // Expire stale single-tap window so the next press doesn't
        // get mis-classified as a double.
        if let Some(prev) = self.last_short_ms {
            if self.now_ms.wrapping_sub(prev) > DOUBLE_TAP_MS {
                self.last_short_ms = None;
            }
        }

        None
    }
}
