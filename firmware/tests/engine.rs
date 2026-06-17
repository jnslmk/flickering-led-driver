//! Host-side unit tests for the flicker engine.
//!
//! Run with: `cargo test --target x86_64-unknown-linux-gnu --tests --no-default-features`
//!
//! These tests exercise the same code that runs on the device, so
//! regressions in the engine are caught on the host.

use flickering_led_driver::config::{
    extract_json_string, write_json_string, CurvePreset, LampConfig,
};
use flickering_led_driver::dim::DimAnimator;
use flickering_led_driver::flicker::Flicker;
use flickering_led_driver::gamma::{gamma, DimCurve};
use flickering_led_driver::mode::{Mode, ModeParams};

const SAMPLE_DT_S: f32 = 1.0 / 200.0; // 200 Hz engine tick

/// Burn-in for `n` ticks to let the engine reach its natural
/// distribution. Without this the very first samples are not
/// representative.
fn burn_in(f: &mut Flicker, n: u32) {
    for _ in 0..n {
        f.tick(SAMPLE_DT_S);
    }
}

#[test]
fn candle_output_stays_within_brightness_window() {
    let mut f = Flicker::new(Mode::Candle, 0x1234_5678);
    let p = ModeParams::for_mode(Mode::Candle);

    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    burn_in(&mut f, 1_000);
    for _ in 0..10_000 {
        let v = f.tick(SAMPLE_DT_S);
        assert!(
            v >= p.min_brightness - 0.01 && v <= p.max_brightness + 0.01,
            "out of range: {} (allowed {}..={})",
            v,
            p.min_brightness,
            p.max_brightness
        );
        min = min.min(v);
        max = max.max(v);
    }
    // Make sure the engine is actually moving, not just stuck at one
    // value. A 0.1 spread is the minimum we'd expect from a candle.
    assert!(max - min > 0.10, "no flicker: min={} max={}", min, max);
}

#[test]
fn steady_mode_is_constant() {
    let mut f = Flicker::new(Mode::Steady, 0xCAFE);
    burn_in(&mut f, 100);
    let first = f.tick(SAMPLE_DT_S);
    for _ in 0..1_000 {
        let v = f.tick(SAMPLE_DT_S);
        assert!(
            (v - first).abs() < 1e-6,
            "Steady drifted: {} vs {}",
            v,
            first
        );
    }
}

#[test]
fn steady_output_is_midpoint_of_window() {
    let p = ModeParams::for_mode(Mode::Steady);
    let mut f = Flicker::new(Mode::Steady, 0);
    let v = f.tick(SAMPLE_DT_S);
    let expected = (p.min_brightness + p.max_brightness) * 0.5;
    assert!((v - expected).abs() < 1e-6);
}

#[test]
fn different_modes_produce_different_spreads() {
    // The slow and medium bands have *different* amplitudes per mode,
    // so a longer sample window sees different variances even when
    // the means are similar. We measure spread (max - min) over
    // 10 000 samples (~50 s of sim time), which is much longer than
    // any of the mode's slow periods.
    fn sample_spread(mode: Mode) -> f32 {
        let mut f = Flicker::new(mode, 0xDEAD_BEEF);
        burn_in(&mut f, 2_000);
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for _ in 0..10_000 {
            let v = f.tick(SAMPLE_DT_S);
            min = min.min(v);
            max = max.max(v);
        }
        max - min
    }
    let candle = sample_spread(Mode::Candle);
    let fire = sample_spread(Mode::Fireplace);
    let oil = sample_spread(Mode::OilLamp);
    // Fireplace has the largest slow+medium amplitudes; it should
    // produce a wider swing than OilLamp, which is the most
    // restrained. Candle sits in the middle.
    assert!(
        fire > oil,
        "fire spread {} should exceed oil spread {}",
        fire,
        oil
    );
    assert!(
        candle > oil,
        "candle spread {} should exceed oil spread {}",
        candle,
        oil
    );
}

#[test]
fn mode_change_takes_effect_immediately() {
    let mut f = Flicker::new(Mode::Steady, 0);
    let v_steady = f.tick(SAMPLE_DT_S);
    f.set_mode(Mode::Candle);
    burn_in(&mut f, 100);
    let v_candle = f.tick(SAMPLE_DT_S);
    assert!((v_steady - v_candle).abs() > 0.01);
}

#[test]
fn gamma_monotonic_and_in_unit_range() {
    for x in 0..=100 {
        let v = x as f32 / 100.0;
        let g = gamma(v);
        assert!(g >= 0.0 && g <= 1.0, "gamma({}) = {} out of range", v, g);
        if x > 0 {
            let g_prev = gamma((x - 1) as f32 / 100.0);
            assert!(g >= g_prev, "gamma not monotonic at {}", x);
        }
    }
}

#[test]
fn gamma_pulls_low_end_toward_zero() {
    // With gamma 2.8, a 0.1 input should map to much less than 0.1
    // output. If the firmware ever changes the curve, this test
    // catches the regression.
    let g = gamma(0.1);
    assert!(g < 0.01, "gamma(0.1) = {} should be near zero", g);
}

#[test]
fn dim_curve_linear_is_identity() {
    let c = DimCurve::Linear;
    for x in 0..=100 {
        let v = x as f32 / 100.0;
        assert!((c.apply(v) - v).abs() < 1e-6);
    }
}

#[test]
fn dim_curve_ease_in_out_is_symmetric_and_bounded() {
    let c = DimCurve::EaseInOut;
    assert!((c.apply(0.0)).abs() < 1e-6);
    assert!((c.apply(1.0) - 1.0).abs() < 1e-6);
    assert!((c.apply(0.5) - 0.5).abs() < 1e-6);
    // Symmetry: c(x) + c(1-x) == 1
    for x in 1..=99 {
        let v = x as f32 / 100.0;
        assert!((c.apply(v) + c.apply(1.0 - v) - 1.0).abs() < 1e-4);
    }
}

#[test]
fn dim_curve_cubic_darkens_low_end() {
    let c = DimCurve::Cubic;
    assert!(c.apply(0.5) < 0.5);
    assert!(c.apply(0.1) < 0.01);
}

#[test]
fn dim_animator_reaches_target() {
    let mut d = DimAnimator::new(0.0, DimCurve::EaseInOut);
    d.set_target(1.0, 0.5);
    let mut elapsed = 0.0;
    while elapsed < 0.5 {
        d.tick(SAMPLE_DT_S);
        elapsed += SAMPLE_DT_S;
    }
    let v = d.current();
    assert!((v - 1.0).abs() < 0.05, "animator overshot/undershot: {}", v);
}

#[test]
fn dim_animator_reramp_starts_from_current() {
    // Ramp from 0.0 to 1.0 over 1 s, then 0.5 s in: value should be
    // ~0.5. Re-target to 0.0 over 1 s; after another 0.5 s, value
    // should be ~0.25 (half-way from 0.5 to 0.0).
    let mut d = DimAnimator::new(0.0, DimCurve::Linear);
    d.set_target(1.0, 1.0);
    d.tick(0.5);
    let mid = d.current();
    assert!((mid - 0.5).abs() < 0.05, "first ramp at midpoint: {}", mid);
    d.set_target(0.0, 1.0);
    d.tick(0.5);
    let v = d.current();
    assert!(
        (v - 0.25).abs() < 0.05,
        "reramp at midpoint should be ~0.25: {}",
        v
    );
}

#[test]
fn dim_animator_instant_mode() {
    // Duration 0 = instant. The first tick should already be at the
    // target.
    let mut d = DimAnimator::new(0.0, DimCurve::Linear);
    d.set_target(0.8, 0.0);
    assert!((d.current() - 0.8).abs() < 1e-6);
}
#[test]
fn all_modes_persist_round_trip() {
    use flickering_led_driver::mode::Mode::*;
    for m in [Candle, OilLamp, Fireplace, Crystal, Steady, CurveEditor] {
        let v = m as u8;
        let round = Mode::from_u8(v).expect("valid mode");
        assert_eq!(m, round);
    }
}

#[test]
fn mode_count_and_ordering() {
    let mut m = Mode::default();
    let order = [
        Mode::OilLamp,
        Mode::Fireplace,
        Mode::Crystal,
        Mode::Steady,
        Mode::CurveEditor,
        Mode::Candle,
    ];
    for &expected in &order {
        m = m.next();
        assert_eq!(m, expected);
    }
}

#[test]
fn default_lamp_config_uses_flash_wifi_defaults() {
    let cfg = LampConfig::default();
    assert_eq!(cfg.ssid_str(), "casino");
    assert_eq!(cfg.password_str(), "casino0805");
    assert_eq!(cfg.hostname_str(), "filament-lamp");
}

#[test]
fn json_string_helpers_round_trip_special_characters() {
    let original = "lamp \"alpha\" \\ blink\n\r\t";
    let mut encoded = heapless::String::<128>::new();
    write_json_string(&mut encoded, original).expect("encode json string");
    assert_eq!(
        encoded.as_str(),
        "\"lamp \\\"alpha\\\" \\\\ blink\\n\\r\\t\""
    );

    let body = {
        let mut s = heapless::String::<192>::new();
        use core::fmt::Write as _;
        write!(
            &mut s,
            "{{\"hostname\":{},\"ssid\":{},\"password\":{}}}",
            encoded, encoded, encoded
        )
        .unwrap();
        s
    };

    let decoded = extract_json_string::<64>(body.as_str(), "hostname").expect("decode json string");
    assert_eq!(decoded.as_str(), original);
    assert_eq!(
        extract_json_string::<64>(body.as_str(), "ssid")
            .expect("decode json string")
            .as_str(),
        original
    );
}

#[test]
fn json_string_helpers_support_bounded_config_fields() {
    let mut cfg = LampConfig::default();
    cfg.hostname = [0; flickering_led_driver::config::HOSTNAME_MAX_LEN];
    cfg.wifi_ssid = [0; flickering_led_driver::config::WIFI_MAX_LEN];
    cfg.wifi_password = [0; flickering_led_driver::config::WIFI_MAX_LEN];
    flickering_led_driver::config::copy_ascii("quote\"slash\\name", &mut cfg.hostname);
    flickering_led_driver::config::copy_ascii("ssid\"value", &mut cfg.wifi_ssid);
    flickering_led_driver::config::copy_ascii("pass\\value", &mut cfg.wifi_password);

    let mut json = heapless::String::<256>::new();
    use core::fmt::Write as _;
    write!(&mut json, "{{\"hostname\":").unwrap();
    write_json_string(&mut json, cfg.hostname_str()).unwrap();
    write!(&mut json, ",\"ssid\":").unwrap();
    write_json_string(&mut json, cfg.ssid_str()).unwrap();
    write!(&mut json, ",\"password\":").unwrap();
    write_json_string(&mut json, cfg.password_str()).unwrap();
    write!(&mut json, "}}").unwrap();

    assert_eq!(
        extract_json_string::<64>(json.as_str(), "hostname")
            .expect("hostname")
            .as_str(),
        "quote\"slash\\name"
    );
    assert_eq!(
        extract_json_string::<64>(json.as_str(), "ssid")
            .expect("ssid")
            .as_str(),
        "ssid\"value"
    );
    assert_eq!(
        extract_json_string::<64>(json.as_str(), "password")
            .expect("password")
            .as_str(),
        "pass\\value"
    );
}

#[test]
fn curve_presets_are_bounded_and_pinned() {
    for preset in [
        CurvePreset::WarmBreath,
        CurvePreset::SlowHeartbeat,
        CurvePreset::CasinoNeon,
    ] {
        let points = preset.points();
        assert_eq!(points[0].t, 0.0);
        assert_eq!(points[points.len() - 1].t, 1.0);
        for pair in points.windows(2) {
            assert!(
                pair[0].t <= pair[1].t,
                "{} has unsorted points",
                preset.name()
            );
        }
        for p in points {
            assert!((0.0..=1.0).contains(&p.t));
            assert!((0.0..=1.0).contains(&p.v));
        }
    }
}

#[test]
fn effect_config_can_change_brightness_window() {
    let mut cfg = flickering_led_driver::config::EffectConfig::preset(Mode::Candle);
    cfg.params.min_brightness = 0.10;
    cfg.params.max_brightness = 0.20;
    cfg.amplitude = 0.5;
    let mut f = Flicker::new(Mode::Candle, 0x1234);
    f.set_effect_config(cfg);
    for _ in 0..1_000 {
        let v = f.tick(SAMPLE_DT_S);
        assert!(
            (0.09..=0.21).contains(&v),
            "configured output out of range: {v}"
        );
    }
}

#[test]
fn curve_editor_uses_curve_points() {
    let mut cfg = flickering_led_driver::config::EffectConfig::preset(Mode::CurveEditor);
    cfg.params.min_brightness = 0.0;
    cfg.params.max_brightness = 1.0;
    cfg.params.fast_amount = 0.0;
    cfg.params.flare_per_s = 0.0;
    cfg.params.dip_per_s = 0.0;
    cfg.curve = [
        flickering_led_driver::config::CurvePoint::new(0.0, 0.25),
        flickering_led_driver::config::CurvePoint::new(0.14, 0.25),
        flickering_led_driver::config::CurvePoint::new(0.28, 0.25),
        flickering_led_driver::config::CurvePoint::new(0.42, 0.25),
        flickering_led_driver::config::CurvePoint::new(0.56, 0.25),
        flickering_led_driver::config::CurvePoint::new(0.70, 0.25),
        flickering_led_driver::config::CurvePoint::new(0.84, 0.25),
        flickering_led_driver::config::CurvePoint::new(1.0, 0.25),
    ];
    let mut f = Flicker::new(Mode::CurveEditor, 0x5678);
    f.set_effect_config(cfg);
    for _ in 0..100 {
        let v = f.tick(SAMPLE_DT_S);
        assert!(
            (v - 0.25).abs() < 0.001,
            "curve output should follow flat curve: {v}"
        );
    }
}
