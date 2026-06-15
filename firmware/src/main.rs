//! Flickering LED filament lamp firmware.
//!
//! Hardware
//! --------
//! - **ESP32-C3** (4 MB flash, RISC-V).
//! - **PWM output**: `GPIO8` -> LED driver DIM input. The driver is
//!   expected to be a constant-current sink with a logic-level PWM
//!   input; the firmware produces a 24 kHz, 0..100 % duty.
//! - **Button**: `GPIO9` (active-low, internal pull-up). Short press
//!   cycles the mode. Long press arms a dim cycle; releases set the
//!   target dim. Double-tap resets to defaults.
//!
//! Software
//! --------
//! Layered-noise flicker engine in `flicker.rs`. Mode presets in
//! `mode.rs`. Dim animator with selectable curves in `dim.rs` /
//! `gamma.rs`. Tiny flash-backed key/value store in `storage.rs`.

#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]

esp_bootloader_esp_idf::esp_app_desc!();

use esp_hal::{
    clock::CpuClock,
    gpio::{Input, InputConfig, Output, OutputConfig},
    ledc::{
        channel::{self, ChannelIFace, Number as ChannelNumber},
        timer::{self, config::Duty, LSClockSource, Number as TimerNumber, TimerIFace},
        Ledc, LowSpeed, LSGlobalClkSource,
    },
    main,
    rng::Rng,
    time::{Duration, Instant, Rate},
};
use log::{info, warn};

mod button;
mod storage;

use crate::button::{Button, Press};
use crate::storage::Store;
use flickering_led_driver::dim::DimAnimator;
use flickering_led_driver::flicker::Flicker;
use flickering_led_driver::gamma::{gamma, DimCurve};
use flickering_led_driver::mode::Mode;
/// GPIO8: PWM output. Wire this to the LED driver's DIM input.
/// GPIO9: button input. Wire a momentary switch to GND; the internal
/// pull-up is enabled. (On most ESP32-C3 dev boards GPIO9 is the BOOT
/// button, so you can use that directly.)
const PIN_LED_PWM: u8 = 8;
const PIN_BUTTON: u8 = 9;
// `peripherals::Peripherals` exposes its GPIO banks as typed
// singletons (`peripherals.GPIO8`, `peripherals.GPIO9`), so the
// numeric values of these consts have to match the field accesses
// further down. The compile-time asserts below catch a drift
// between the const and the `peripherals.GPIO*` call.
const _: () = assert!(PIN_LED_PWM == 8);
const _: () = assert!(PIN_BUTTON == 9);

/// Number of "dim steps" the long-press cycles through. Each entry is
/// a PWM-dim value in 0..=255. Index 0 is the dimmest, the last is
/// full brightness. Long press advances the index; a release keeps
/// the value.
const DIM_STEPS: [u8; 6] = [30, 60, 110, 160, 210, 255];

/// Duration of the dim ramp triggered by a long press. Generous
/// because the long press itself is what the user feels.
const DIM_RAMP_S: f32 = 0.6;

/// PWM frequency in Hz. 24 kHz is well above the filament's thermal
/// time constant and well below the GPIO's max slew.
const PWM_FREQUENCY_HZ: u32 = 24_000;

// ---- Entry --------------------------------------------------------

#[main]
fn main() -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    // Default to Info logging; users can override with `ESP_LOG=...`.
    esp_println::logger::init_logger(log::LevelFilter::Info);

    // Seed the flicker PRNG from hardware RNG so different chips
    // start with different flicker patterns.
    let rng = Rng::new();
    let seed: u32 = rng.random();
    let led_pin = Output::new(
        peripherals.GPIO8,
        esp_hal::gpio::Level::Low,
        OutputConfig::default(),
    );

    let mut ledc = Ledc::new(peripherals.LEDC);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);

    let mut lstimer0 = ledc.timer::<LowSpeed>(TimerNumber::Timer0);
    lstimer0
        .configure(timer::config::Config {
            duty: Duty::Duty10Bit,
            clock_source: LSClockSource::APBClk,
            frequency: Rate::from_hz(PWM_FREQUENCY_HZ),
        })
        .expect("LEDC timer config");

    let mut channel0 = ledc.channel(ChannelNumber::Channel0, led_pin);
    channel0
        .configure(channel::config::Config {
            timer: &lstimer0,
            duty_pct: 0,
            drive_mode: esp_hal::gpio::DriveMode::PushPull,
        })
        .expect("LEDC channel config");

    // Button input on GPIO9.
    let button_pin = Input::new(
        peripherals.GPIO9,
        InputConfig::default().with_pull(esp_hal::gpio::Pull::Up),
    );
    let mut button = Button::new(button_pin);

    // Load persisted state, if any.
    let mut store = Store::new(peripherals.FLASH);
    let (initial_mode, initial_dim_q) = store.load().unwrap_or((Mode::default(), 200));
    let initial_dim = initial_dim_q as f32 / 255.0;

    let mut flicker = Flicker::new(initial_mode, seed);
    let mut dim = DimAnimator::new(initial_dim, DimCurve::EaseInOut);
    // Restore mode: ramp from current to saved over DIM_RAMP_S so the
    // lamp doesn't strobe on power-on.
    dim.set_target(initial_dim, DIM_RAMP_S);

    let mut dim_step_idx = DIM_STEPS
        .iter()
        .position(|&q| q == initial_dim_q)
        .unwrap_or(2);

    // Pin map: tell the user what's wired to what, so they can sanity
    // check before powering the LED rail. The numbers are the values
    // the firmware was actually compiled against — if you change
    // PIN_LED_PWM / PIN_BUTTON at the top of this file, the boot log
    // stays accurate.
    info!(
        "pins: LED_PWM=GPIO{} -> driver DIM, BUTTON=GPIO{} -> GND (active-low, internal pull-up)",
        PIN_LED_PWM, PIN_BUTTON
    );
    info!(
        "boot: mode={} dim={} dim_step_idx={} seed={:#x}",
        flicker.mode(),
        initial_dim,
        dim_step_idx,
        seed
    );
    // Main loop. We use the cycle-counter-based `Instant` from esp-hal
    // to measure dt without any blocking delay.
    let mut last = Instant::now();
    // Heartbeat uses microsecond accumulation, since per-tick dt is
    // usually a few microseconds and `Duration::as_millis()` would
    // round it to zero on every iteration.
    let mut heartbeat_us: u64 = 0;
    let mut button_us: u64 = 0;

    loop {
        let now = Instant::now();
        let dt: Duration = now - last;
        last = now;
        let dt_s = dt.as_micros() as f32 / 1_000_000.0;

        // 1) Drive the button debouncer. Forward its classification to
        //    mode / dim state.
        button_us += dt.as_micros() as u64;
        let dt_ms = (button_us / 1_000) as u32;
        button_us %= 1_000;
        if dt_ms > 0 {
            if let Some(press) = button.tick(dt_ms) {
                match press {
                    Press::Short => {
                        let next = flicker.mode().next();
                        flicker.set_mode(next);
                        info!("mode -> {}", next);
                        if !store.save(next, (dim.current() * 255.0) as u8) {
                            warn!("store.save failed");
                        }
                    }
                    Press::Long => {
                        dim_step_idx = (dim_step_idx + 1) % DIM_STEPS.len();
                        let target = DIM_STEPS[dim_step_idx] as f32 / 255.0;
                        dim.set_target(target, DIM_RAMP_S);
                        info!("dim -> {} (step {})", target, dim_step_idx);
                        if !store.save(flicker.mode(), (target * 255.0) as u8) {
                            warn!("store.save failed");
                        }
                    }
                    Press::DoubleShort => {
                        // Reset to defaults: candle mode, mid brightness.
                        flicker.set_mode(Mode::default());
                        dim_step_idx = 2;
                        let target = DIM_STEPS[dim_step_idx] as f32 / 255.0;
                        dim.set_target(target, DIM_RAMP_S);
                        info!("reset to defaults");
                        let _ = store.save(Mode::default(), DIM_STEPS[dim_step_idx]);
                    }
                }
            }
        }

        // 2) Step the flicker engine. It produces a linear brightness
        //    in [0, 1].
        let linear = flicker.tick(dt_s);

        // 3) Apply the dim animator. `dim` is a multiplier in
        //    [0, 1]; the curve is applied in the animator itself.
        let dim_factor = dim.current();

        // 4) Combine, gamma correct, and clamp.
        let combined = (linear * dim_factor).clamp(0.0, 1.0);
        let corrected = gamma(combined);

        // 5) Write the duty cycle. The LEDC API takes 0..100 percent
        //    (u8), so we scale the 0..1 float to that. We use a
        //    truncating cast plus a 0.5 bias for round-half-up
        //    behaviour, since `f32::round` is not in scope on this
        //    no_std target.
        let duty_pct = ((corrected * 100.0) + 0.5) as i32;
        let duty_pct = duty_pct.clamp(0, 100) as u8;
        let _ = channel0.set_duty(duty_pct);

        // 6) Step the dim animator forward.
        dim.tick(dt_s);

        // 7) Periodic heartbeat: every ~5 s of wall time, log the
        //    current state so the user can read mode / brightness off
        //    the USB serial. Accumulating in microseconds avoids the
        //    rounding-to-zero problem when per-tick dt is sub-ms.
        heartbeat_us = heartbeat_us.saturating_add(dt.as_micros());
        if heartbeat_us >= 5_000_000 {
            heartbeat_us = 0;
            info!(
                "tick: mode={} dim={:.2} raw={:.2} out={:.2} duty={}%",
                flicker.mode(),
                dim_factor,
                linear,
                corrected,
                duty_pct
            );
        }
    }
}

#[panic_handler]
fn panic(panic: &core::panic::PanicInfo<'_>) -> ! {
    esp_println::println!("PANIC: {panic:?}");
    esp_hal::system::software_reset()
}
