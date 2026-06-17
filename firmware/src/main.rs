//! Flickering LED filament lamp firmware.
//!
//! Hardware
//! --------
//! - **ESP32-C3** (4 MB flash, RISC-V).
//! - **PWM output**: `GPIO21` -> LED driver DIM input. The driver is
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

use core::cell::RefCell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicU8, Ordering};

use embassy_executor::Spawner;
use embassy_net::{DhcpConfig, Runner, Stack, StackResources};
use embassy_time::{Duration as EmbassyDuration, Timer};
use embedded_io_async::Write as _;
use embedded_storage::nor_flash::{NorFlash, ReadNorFlash};
use esp_alloc as _;
use esp_hal::{
    clock::CpuClock,
    gpio::{Input, InputConfig, Output, OutputConfig},
    interrupt::software::SoftwareInterruptControl,
    ledc::{
        channel::{self, ChannelIFace, Number as ChannelNumber},
        timer::{self, config::Duty, LSClockSource, Number as TimerNumber, TimerIFace},
        LSGlobalClkSource, Ledc, LowSpeed,
    },
    ram,
    rng::Rng,
    time::{Duration, Instant, Rate},
    timer::timg::TimerGroup,
};
use esp_radio::wifi::{
    new as wifi_new, sta::StationConfig, Config as WifiConfig, ControllerConfig, Interface,
    WifiController,
};
use log::{info, warn};
use static_cell::StaticCell;

mod button;
mod mdns;
mod storage;

use crate::button::{Button, Press};
use crate::storage::Store;
use critical_section::Mutex;
use esp_bootloader_esp_idf::{
    ota::OtaImageState,
    ota_updater::OtaUpdater,
    partitions::{self, AppPartitionSubType, PartitionType},
};
use flickering_led_driver::config::{copy_ascii, LampConfig, SyncRole};
use flickering_led_driver::dim::DimAnimator;
use flickering_led_driver::flicker::Flicker;
use flickering_led_driver::gamma::{gamma, DimCurve};
use flickering_led_driver::mode::Mode;

const PIN_LED_PWM: u8 = 21;
const PIN_BUTTON: u8 = 9;
const _: () = assert!(PIN_LED_PWM == 21);
const _: () = assert!(PIN_BUTTON == 9);

const DIM_STEPS: [u8; 6] = [30, 60, 110, 160, 210, 255];
const DIM_RAMP_S: f32 = 0.6;
const PWM_FREQUENCY_HZ: u32 = 24_000;

static CURRENT_DIM_Q: AtomicU8 = AtomicU8::new(200);
static CURRENT_CONFIG: Mutex<RefCell<Option<LampConfig>>> = Mutex::new(RefCell::new(None));
static SAVED_CONFIG: Mutex<RefCell<Option<LampConfig>>> = Mutex::new(RefCell::new(None));
static PENDING_CONFIG: Mutex<RefCell<Option<LampConfig>>> = Mutex::new(RefCell::new(None));
static STORE: Mutex<RefCell<Option<Store<'static>>>> = Mutex::new(RefCell::new(None));

#[no_mangle]
static mut mesh_sta_auth_expire_time: u32 = 0;

#[no_mangle]
static mut g_espnow_user_oui: [u8; 3] = [0x18, 0xfe, 0x34];

#[no_mangle]
extern "C" fn misc_nvs_init() -> i32 {
    0
}

#[no_mangle]
extern "C" fn misc_nvs_deinit() {}

macro_rules! mk_static {
    ($t:ty, $val:expr) => {{
        static CELL: StaticCell<$t> = StaticCell::new();
        CELL.uninit().write($val)
    }};
}

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    esp_println::logger::init_logger(log::LevelFilter::Info);
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 36 * 1024);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    let sw_int = SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    esp_rtos::start(timg0.timer0, sw_int.software_interrupt0);

    let rng = Rng::new();
    let seed: u32 = rng.random();

    let led_pin = Output::new(
        peripherals.GPIO21,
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

    let button_pin = Input::new(
        peripherals.GPIO9,
        InputConfig::default().with_pull(esp_hal::gpio::Pull::Up),
    );
    let mut button = Button::new(button_pin);

    let mut store = Store::new(peripherals.FLASH);
    let (mut lamp_config, initial_dim_q) = store
        .load_config()
        .unwrap_or_else(|| (LampConfig::default(), 200));
    set_store(store);
    set_current_config(lamp_config);
    set_saved_config(lamp_config);
    CURRENT_DIM_Q.store(initial_dim_q, Ordering::Relaxed);
    let initial_dim = initial_dim_q as f32 / 255.0;
    let mut flicker = Flicker::new(lamp_config.effect.mode, seed);
    flicker.set_effect_config(lamp_config.effect);
    let mut dim = DimAnimator::new(initial_dim, DimCurve::EaseInOut);
    dim.set_target(initial_dim, DIM_RAMP_S);
    let mut dim_step_idx = DIM_STEPS
        .iter()
        .position(|&q| q == initial_dim_q)
        .unwrap_or(2);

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
    info!(
        "wifi defaults: ssid={} hostname={} role={:?}",
        lamp_config.ssid_str(),
        lamp_config.hostname_str(),
        lamp_config.sync_role
    );

    let station_config = WifiConfig::Station(
        StationConfig::default()
            .with_ssid(lamp_config.ssid_str())
            .with_password(lamp_config.password_str().into()),
    );
    // Workaround for an esp-radio 0.18 bug where the 4-way WPA2
    // handshake times out (AuthenticationExpired) on some boards.
    // Re-asserting the max tx power with a non-default value (30,
    // matching the bitaxe fix from espressif/arduino-esp32#2144)
    // restores connectivity. See esp-rs/esp-hal#5631.
    let (mut controller, interfaces) = wifi_new(
        peripherals.WIFI,
        ControllerConfig::default().with_initial_config(station_config),
    )
    .expect("wifi controller");
    controller
        .set_max_tx_power(30)
        .expect("set_max_tx_power(30)");
    let wifi_interface = interfaces.station;

    let mut dhcp = DhcpConfig::default();
    let mut hostname = heapless::String::new();
    let _ = write!(&mut hostname, "{}", lamp_config.hostname_str());
    dhcp.hostname = Some(hostname);
    let net_config = embassy_net::Config::dhcpv4(dhcp);
    let net_seed = (rng.random() as u64) << 32 | rng.random() as u64;
    let (stack, runner) = embassy_net::new(
        wifi_interface,
        net_config,
        mk_static!(StackResources<5>, StackResources::<5>::new()),
        net_seed,
    );

    spawner.spawn(connection(controller).unwrap());
    spawner.spawn(net_task(runner).unwrap());
    spawner.spawn(mdns_task(stack).unwrap());
    spawner.spawn(web_task(stack).unwrap());
    spawner.spawn(web_task(stack).unwrap());
    spawner.spawn(web_task(stack).unwrap());
    info!("wifi: connecting to ssid={} ...", lamp_config.ssid_str());
    stack.wait_config_up().await;
    if let Some(config) = stack.config_v4() {
        info!(
            "wifi: got ip={} hostname={} http=http://{}/",
            config.address,
            lamp_config.hostname_str(),
            config.address.address()
        );
    }

    let mut last = Instant::now();
    let mut heartbeat_us: u64 = 0;
    let mut button_us: u64 = 0;

    loop {
        let now = Instant::now();
        let dt: Duration = now - last;
        last = now;
        let dt_s = dt.as_micros() as f32 / 1_000_000.0;

        if let Some(mut cfg) = take_pending_config() {
            cfg.effect.sanitize();
            lamp_config = cfg;
            flicker.set_effect_config(lamp_config.effect);
            set_current_config(lamp_config);
            info!(
                "config -> mode={} hostname={} ssid={} (REST)",
                lamp_config.effect.mode,
                lamp_config.hostname_str(),
                lamp_config.ssid_str()
            );
        }

        button_us += dt.as_micros() as u64;
        let dt_ms = (button_us / 1_000) as u32;
        button_us %= 1_000;
        if dt_ms > 0 {
            if let Some(press) = button.tick(dt_ms) {
                match press {
                    Press::Short => {
                        let next = flicker.mode().next();
                        lamp_config.effect.mode = next;
                        lamp_config.effect.params =
                            flickering_led_driver::mode::ModeParams::for_mode(next);
                        flicker.set_effect_config(lamp_config.effect);
                        set_current_config(lamp_config);
                        info!("mode -> {}", next);
                        if !save_config_via_store(&lamp_config, (dim.current() * 255.0) as u8) {
                            warn!("store.save failed");
                        } else {
                            set_saved_config(lamp_config);
                        }
                    }
                    Press::Long => {
                        dim_step_idx = (dim_step_idx + 1) % DIM_STEPS.len();
                        let target = DIM_STEPS[dim_step_idx] as f32 / 255.0;
                        dim.set_target(target, DIM_RAMP_S);
                        info!("dim -> {} (step {})", target, dim_step_idx);
                        if !save_config_via_store(&lamp_config, (target * 255.0) as u8) {
                            warn!("store.save failed");
                        } else {
                            set_saved_config(lamp_config);
                        }
                        CURRENT_DIM_Q.store(DIM_STEPS[dim_step_idx], Ordering::Relaxed);
                    }
                    Press::DoubleShort => {
                        lamp_config.effect =
                            flickering_led_driver::config::EffectConfig::preset(Mode::default());
                        flicker.set_effect_config(lamp_config.effect);
                        set_current_config(lamp_config);
                        dim_step_idx = 2;
                        let target = DIM_STEPS[dim_step_idx] as f32 / 255.0;
                        dim.set_target(target, DIM_RAMP_S);
                        info!("reset to defaults");
                        if !save_config_via_store(&lamp_config, DIM_STEPS[dim_step_idx]) {
                            warn!("store.save failed");
                        } else {
                            set_saved_config(lamp_config);
                        }
                        CURRENT_DIM_Q.store(DIM_STEPS[dim_step_idx], Ordering::Relaxed);
                    }
                }
            }
        }

        let linear = flicker.tick(dt_s);
        let dim_factor = dim.current();
        let combined = (linear * dim_factor).clamp(0.0, 1.0);
        let corrected = gamma(combined);
        let duty_pct = ((corrected * 100.0) + 0.5) as i32;
        let duty_pct = duty_pct.clamp(0, 100) as u8;
        let _ = channel0.set_duty(duty_pct);
        dim.tick(dt_s);
        CURRENT_DIM_Q.store((dim.current() * 255.0 + 0.5) as u8, Ordering::Relaxed);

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

        Timer::after(EmbassyDuration::from_millis(1)).await;
    }
}

#[embassy_executor::task]
async fn connection(mut controller: WifiController<'static>) {
    loop {
        match controller.connect_async().await {
            Ok(info) => {
                info!("wifi: connected to {:?}", info);
                let info = controller.wait_for_disconnect_async().await.ok();
                warn!("wifi: disconnected: {:?}", info);
            }
            Err(e) => warn!("wifi: connect failed: {e:?}"),
        }
        Timer::after(EmbassyDuration::from_secs(5)).await;
    }
}

#[embassy_executor::task]
async fn net_task(mut runner: Runner<'static, Interface<'static>>) {
    runner.run().await
}

#[embassy_executor::task]
async fn mdns_task(stack: Stack<'static>) {
    mdns::run(stack).await
}

#[embassy_executor::task(pool_size = 3)]
async fn web_task(stack: Stack<'static>) {
    stack.wait_config_up().await;
    info!("http: listening on port 80");
    let mut rx = [0u8; 2048];
    let mut tx = [0u8; 4096];
    let mut request = [0u8; 4096];
    loop {
        let mut socket = embassy_net::tcp::TcpSocket::new(stack, &mut rx, &mut tx);
        socket.set_timeout(Some(EmbassyDuration::from_secs(8)));
        if socket.accept(80).await.is_err() {
            socket.abort();
            continue;
        }
        let n = read_http_request(&mut socket, &mut request).await;
        handle_http(&request[..n], &mut socket).await;
        Timer::after(EmbassyDuration::from_millis(100)).await;
        socket.close();
        Timer::after(EmbassyDuration::from_millis(200)).await;
        socket.abort();
    }
}

async fn read_http_request(
    socket: &mut embassy_net::tcp::TcpSocket<'_>,
    request: &mut [u8],
) -> usize {
    let mut len = 0;
    loop {
        if let Some(head_end) = header_end(&request[..len]) {
            let first = core::str::from_utf8(&request[..head_end])
                .ok()
                .and_then(|head| head.lines().next())
                .unwrap_or("");
            if first.starts_with("POST /api/ota ") {
                return len;
            }
            let expected = core::str::from_utf8(&request[..head_end])
                .ok()
                .and_then(content_length)
                .map(|body_len| (head_end + 4).saturating_add(body_len))
                .unwrap_or(head_end + 4);
            if len >= expected || len == request.len() {
                return len;
            }
        } else if len == request.len() {
            return len;
        }
        let n = socket.read(&mut request[len..]).await.unwrap_or(0);
        if n == 0 {
            return len;
        }
        len += n;
    }
}

fn header_end(req: &[u8]) -> Option<usize> {
    req.windows(4).position(|w| w == b"\r\n\r\n")
}

fn request_first_line(req: &[u8]) -> Option<&str> {
    let head_end = header_end(req)?;
    core::str::from_utf8(&req[..head_end]).ok()?.lines().next()
}

fn request_headers(req: &[u8]) -> Option<&str> {
    let head_end = header_end(req)?;
    core::str::from_utf8(&req[..head_end]).ok()
}

fn content_length(headers: &str) -> Option<usize> {
    for line in headers.lines().skip(1) {
        let (key, value) = line.split_once(':')?;
        if key.trim().eq_ignore_ascii_case("content-length") {
            return value.trim().parse().ok();
        }
    }
    None
}

async fn handle_http(req: &[u8], socket: &mut embassy_net::tcp::TcpSocket<'_>) {
    let first = request_first_line(req).unwrap_or("");
    let headers = request_headers(req).unwrap_or("");
    let body = header_end(req)
        .and_then(|i| req.get(i + 4..))
        .unwrap_or(&[]);
    let body_text = core::str::from_utf8(body).unwrap_or("");
    if first.starts_with("GET / ") || first.starts_with("GET /index.html ") {
        respond(
            socket,
            "text/html; charset=utf-8",
            include_str!("../web/index.html"),
        )
        .await;
    } else if first.starts_with("GET /style.css ") {
        respond(
            socket,
            "text/css; charset=utf-8",
            include_str!("../web/style.css"),
        )
        .await;
    } else if first.starts_with("GET /app.js ") {
        respond(
            socket,
            "application/javascript; charset=utf-8",
            include_str!("../web/app.js"),
        )
        .await;
    } else if first.starts_with("GET /api/config ") {
        let json = config_json();
        respond(socket, "application/json", json.as_str()).await;
    } else if first.starts_with("GET /api/ota ") {
        respond_ota_status(socket).await;
    } else if first.starts_with("GET /api/effect") || first.starts_with("POST /api/effect") {
        let mode = parse_mode(first).or_else(|| parse_mode(body_text));
        respond_mode(socket, mode).await;
    } else if first.starts_with("PUT /api/config") {
        let mut cfg = get_current_config();
        apply_config_body(body_text, &mut cfg);
        stage_config(cfg);
        respond_config_snapshot(socket, cfg, false, true, None).await;
    } else if first.starts_with("POST /api/config") {
        let mut cfg = get_current_config();
        apply_config_body(body_text, &mut cfg);
        stage_config(cfg);
        let dim_q = current_dim_q();
        if save_config_via_store(&cfg, dim_q) {
            set_saved_config(cfg);
            respond_config_snapshot(socket, cfg, true, true, None).await;
        } else {
            let json = build_config_json(
                cfg,
                get_saved_config(),
                false,
                Some(false),
                Some("store.save_config failed"),
            );
            write_response(socket, 500, "application/json", json.as_str()).await;
        }
    } else if first.starts_with("POST /api/ota ") {
        handle_ota_upload(req, headers, socket).await;
    } else {
        write_response(socket, 404, "text/plain; charset=utf-8", "not found").await;
    }
}

fn config_json() -> heapless::String<2048> {
    build_config_json(get_current_config(), get_saved_config(), true, None, None)
}

fn get_current_config() -> LampConfig {
    critical_section::with(|cs| {
        CURRENT_CONFIG
            .borrow_ref(cs)
            .as_ref()
            .copied()
            .unwrap_or_else(LampConfig::default)
    })
}

fn set_current_config(cfg: LampConfig) {
    critical_section::with(|cs| CURRENT_CONFIG.borrow_ref_mut(cs).replace(cfg));
}

fn get_saved_config() -> LampConfig {
    critical_section::with(|cs| {
        SAVED_CONFIG
            .borrow_ref(cs)
            .as_ref()
            .copied()
            .unwrap_or_else(LampConfig::default)
    })
}

fn set_saved_config(cfg: LampConfig) {
    critical_section::with(|cs| SAVED_CONFIG.borrow_ref_mut(cs).replace(cfg));
}

fn stage_config(cfg: LampConfig) {
    set_current_config(cfg);
    critical_section::with(|cs| PENDING_CONFIG.borrow_ref_mut(cs).replace(cfg));
}

fn take_pending_config() -> Option<LampConfig> {
    critical_section::with(|cs| PENDING_CONFIG.borrow_ref_mut(cs).take())
}

fn current_dim_q() -> u8 {
    CURRENT_DIM_Q.load(Ordering::Relaxed)
}

fn set_store(store: Store<'static>) {
    critical_section::with(|cs| STORE.borrow_ref_mut(cs).replace(store));
}

fn with_store<R>(f: impl FnOnce(&mut Store<'static>) -> R) -> Option<R> {
    critical_section::with(|cs| {
        let mut borrow = STORE.borrow_ref_mut(cs);
        let store = borrow.as_mut()?;
        Some(f(store))
    })
}

fn save_config_via_store(cfg: &LampConfig, dim_q: u8) -> bool {
    with_store(|store| store.save_config(cfg, dim_q)).unwrap_or(false)
}

fn build_config_json(
    current: LampConfig,
    saved: LampConfig,
    ok: bool,
    persisted: Option<bool>,
    error: Option<&str>,
) -> heapless::String<2048> {
    let mut out = heapless::String::<2048>::new();
    let _ = write!(&mut out, "{{\"ok\":{}", ok);
    if let Some(persisted) = persisted {
        let _ = write!(&mut out, ",\"persisted\":{}", persisted);
    }
    let _ = write!(
        &mut out,
        ",\"dirty\":{},\"config\":",
        current != saved
    );
    let _ = write_lamp_config_json(&mut out, &current);
    let _ = write!(&mut out, ",\"saved\":");
    let _ = write_lamp_config_json(&mut out, &saved);
    if let Some(error) = error {
        let _ = write!(&mut out, ",\"error\":\"{}\"", error);
    }
    let _ = write!(
        &mut out,
        ",\"api\":{{\"effect\":\"/api/effect?mode={}\",\"config\":\"/api/config\",\"ota\":\"/api/ota\"}}}}",
        effect_api_mode(current.effect.mode)
    );
    out
}

fn write_lamp_config_json(
    out: &mut heapless::String<2048>,
    cfg: &LampConfig,
) -> core::fmt::Result {
    write!(
        out,
        "{{\"hostname\":\"{}\",\"ssid\":\"{}\",\"password\":\"{}\",\"mode\":\"{}\",\"syncRole\":\"{:?}\",\"effect\":{{\"speed\":{},\"amplitude\":{},\"min\":{},\"max\":{},\"timingScale\":{},\"curve\":[",
        cfg.hostname_str(),
        cfg.ssid_str(),
        cfg.password_str(),
        cfg.effect.mode.name(),
        cfg.sync_role,
        cfg.effect.speed,
        cfg.effect.amplitude,
        cfg.effect.params.min_brightness,
        cfg.effect.params.max_brightness,
        cfg.effect.timing_scale
    )?;
    for (i, point) in cfg.effect.curve.iter().enumerate() {
        if i > 0 {
            write!(out, ",")?;
        }
        write!(out, "{{\"t\":{},\"v\":{}}}", point.t, point.v)?;
    }
    write!(out, "]}}}}")
}

fn effect_api_mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Candle => "Candle",
        Mode::OilLamp => "Oil%20Lamp",
        Mode::Fireplace => "Fireplace",
        Mode::Crystal => "Crystal",
        Mode::Steady => "Steady",
        Mode::CurveEditor => "Curve%20Editor",
    }
}

fn ota_slot_name(slot: AppPartitionSubType) -> &'static str {
    match slot {
        AppPartitionSubType::Factory => "factory",
        AppPartitionSubType::Ota0 => "ota_0",
        AppPartitionSubType::Ota1 => "ota_1",
        AppPartitionSubType::Ota2 => "ota_2",
        AppPartitionSubType::Ota3 => "ota_3",
        AppPartitionSubType::Ota4 => "ota_4",
        AppPartitionSubType::Ota5 => "ota_5",
        AppPartitionSubType::Ota6 => "ota_6",
        AppPartitionSubType::Ota7 => "ota_7",
        AppPartitionSubType::Ota8 => "ota_8",
        AppPartitionSubType::Ota9 => "ota_9",
        AppPartitionSubType::Ota10 => "ota_10",
        AppPartitionSubType::Ota11 => "ota_11",
        AppPartitionSubType::Ota12 => "ota_12",
        AppPartitionSubType::Ota13 => "ota_13",
        AppPartitionSubType::Ota14 => "ota_14",
        AppPartitionSubType::Ota15 => "ota_15",
        AppPartitionSubType::Test => "test",
    }
}

fn ota_next_slot() -> Option<(AppPartitionSubType, usize)> {
    with_store(|store| {
        let mut partition_table = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
        let mut updater = OtaUpdater::new(store.flash_mut(), &mut partition_table).ok()?;
        let (partition, slot) = updater.next_partition().ok()?;
        Some((slot, partition.capacity()))
    })
    .flatten()
}

fn ota_write_chunk(slot: AppPartitionSubType, offset: usize, bytes: &[u8]) -> bool {
    with_store(|store| {
        let mut partition_table = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
        let pt = partitions::read_partition_table(store.flash_mut(), &mut partition_table).ok()?;
        let partition = pt.find_partition(PartitionType::App(slot)).ok()??;
        let mut region = partition.as_embedded_storage(store.flash_mut());
        NorFlash::write(&mut region, offset as u32, bytes).ok()?;
        Some(())
    })
    .flatten()
    .is_some()
}

fn ota_erase_partition(slot: AppPartitionSubType, erase_len: usize) -> Result<(), &'static str> {
    with_store(|store| -> Result<(), &'static str> {
        let mut partition_table = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
        let pt = partitions::read_partition_table(store.flash_mut(), &mut partition_table)
            .map_err(|_| "partition_table")?;
        let partition = pt
            .find_partition(PartitionType::App(slot))
            .map_err(|_| "find_partition")?
            .ok_or("missing_partition")?;
        let start = partition.offset();
        let erase_cap = partition.len() as usize;
        let erase_len = erase_len.min(erase_cap);
        erase_flash_range(store.flash_mut(), start, erase_len).map_err(|_| "erase")?;
        Ok(())
    })
    .ok_or("store")?
}

fn erase_flash_range<F: NorFlash>(
    flash: &mut F,
    start: u32,
    erase_len: usize,
) -> Result<(), F::Error> {
    let erase_size = F::ERASE_SIZE.max(1);
    let end = erase_len
        .div_ceil(erase_size)
        .saturating_mul(erase_size)
        .min(flash.capacity().saturating_sub(start as usize));
    let mut from = start as usize;
    let end = from + end;
    while from < end {
        let to = (from + erase_size).min(end);
        NorFlash::erase(flash, from as u32, to as u32)?;
        from = to;
    }
    Ok(())
}

fn ota_activate(slot: AppPartitionSubType) -> bool {
    with_store(|store| {
        let mut partition_table = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
        let mut updater = OtaUpdater::new(store.flash_mut(), &mut partition_table).ok()?;
        updater
            .ota_data()
            .ok()?
            .set_current_app_partition(slot)
            .ok()?;
        updater
            .ota_data()
            .ok()?
            .set_current_ota_state(OtaImageState::New)
            .ok()?;
        Some(())
    })
    .flatten()
    .is_some()
}

async fn respond_ota_status(socket: &mut embassy_net::tcp::TcpSocket<'_>) {
    let mut json = heapless::String::<256>::new();
    if let Some((slot, capacity)) = ota_next_slot() {
        let _ = write!(
            &mut json,
            "{{\"ok\":true,\"enabled\":true,\"nextSlot\":\"{}\",\"capacity\":{}}}",
            ota_slot_name(slot),
            capacity
        );
    } else {
        let _ = write!(&mut json, "{{\"ok\":false,\"enabled\":false}}");
    }
    respond(socket, "application/json", json.as_str()).await;
}

async fn handle_ota_upload(
    req: &[u8],
    headers: &str,
    socket: &mut embassy_net::tcp::TcpSocket<'_>,
) {
    let Some(content_length) = content_length(headers) else {
        write_response(
            socket,
            411,
            "application/json",
            "{\"ok\":false,\"error\":\"missing content-length\"}",
        )
        .await;
        return;
    };

    let Some((target_slot, capacity)) = ota_next_slot() else {
        write_response(
            socket,
            503,
            "application/json",
            "{\"ok\":false,\"error\":\"ota unavailable\"}",
        )
        .await;
        return;
    };

    if content_length == 0 {
        write_response(
            socket,
            400,
            "application/json",
            "{\"ok\":false,\"error\":\"empty firmware image\"}",
        )
        .await;
        return;
    }
    if content_length > capacity {
        let mut json = heapless::String::<192>::new();
        let _ = write!(
            &mut json,
            "{{\"ok\":false,\"error\":\"firmware too large\",\"capacity\":{},\"requested\":{}}}",
            capacity, content_length
        );
        write_response(socket, 413, "application/json", json.as_str()).await;
        return;
    }

    // OTA writes are not guaranteed to flip stale bits back to 1, so
    // erase the target slot before streaming the new image into it.
    if let Err(reason) = ota_erase_partition(target_slot, content_length) {
        let mut json = heapless::String::<192>::new();
        let _ = write!(
            &mut json,
            "{{\"ok\":false,\"error\":\"flash erase failed\",\"reason\":\"{}\"}}",
            reason
        );
        write_response(
            socket,
            500,
            "application/json",
            json.as_str(),
        )
        .await;
        return;
    }

    let body = header_end(req)
        .and_then(|i| req.get(i + 4..))
        .unwrap_or(&[]);
    let mut received = 0usize;
    let mut pending = [0u8; 4096];
    let mut pending_len = 0usize;
    let mut body_prefix = body;
    let mut socket_buf = [0u8; 1024];

    while received < content_length {
        let source = if !body_prefix.is_empty() {
            let chunk = body_prefix;
            body_prefix = &[];
            chunk
        } else {
            let n = socket.read(&mut socket_buf).await.unwrap_or(0);
            if n == 0 {
                write_response(
                    socket,
                    400,
                    "application/json",
                    "{\"ok\":false,\"error\":\"unexpected end of upload\"}",
                )
                .await;
                return;
            }
            &socket_buf[..n]
        };

        let mut source = source;
        while !source.is_empty() && received < content_length {
            let take = source
                .len()
                .min(content_length - received)
                .min(pending.len() - pending_len);
            pending[pending_len..pending_len + take].copy_from_slice(&source[..take]);
            pending_len += take;
            received += take;
            source = &source[take..];

            if pending_len == pending.len() {
                let offset = received - pending_len;
                if !ota_write_chunk(target_slot, offset, &pending[..pending_len]) {
                    write_response(
                        socket,
                        500,
                        "application/json",
                        "{\"ok\":false,\"error\":\"flash write failed\"}",
                    )
                    .await;
                    return;
                }
                pending_len = 0;
            }
        }
    }

    if pending_len > 0 {
        let offset = received - pending_len;
        if !ota_write_chunk(target_slot, offset, &pending[..pending_len]) {
            write_response(
                socket,
                500,
                "application/json",
                "{\"ok\":false,\"error\":\"flash write failed\"}",
            )
            .await;
            return;
        }
    }

    if !ota_activate(target_slot) {
        write_response(
            socket,
            500,
            "application/json",
            "{\"ok\":false,\"error\":\"failed to activate ota slot\"}",
        )
        .await;
        return;
    }

    let mut json = heapless::String::<256>::new();
    let _ = write!(
        &mut json,
        "{{\"ok\":true,\"rebooting\":true,\"slot\":\"{}\",\"bytes\":{}}}",
        ota_slot_name(target_slot),
        received
    );
    respond(socket, "application/json", json.as_str()).await;
    Timer::after(EmbassyDuration::from_millis(250)).await;
    esp_hal::system::software_reset();
}

fn apply_config_body(body: &str, cfg: &mut LampConfig) {
    if let Some(mode) = parse_mode(body) {
        cfg.effect.mode = mode;
        cfg.effect.params = flickering_led_driver::mode::ModeParams::for_mode(mode);
    }
    if let Some(v) = extract_json_str(body, "hostname") {
        copy_ascii(v, &mut cfg.hostname);
    }
    if let Some(v) = extract_json_str(body, "ssid") {
        copy_ascii(v, &mut cfg.wifi_ssid);
    }
    if let Some(v) = extract_json_str(body, "password") {
        copy_ascii(v, &mut cfg.wifi_password);
    }
    if let Some(v) = extract_json_str(body, "syncRole") {
        cfg.sync_role = match v {
            "Main" => SyncRole::Main,
            "Follower" => SyncRole::Follower,
            _ => SyncRole::Standalone,
        };
    }
    if let Some(v) = extract_json_num(body, "speed") {
        cfg.effect.speed = v;
    }
    if let Some(v) = extract_json_num(body, "amplitude") {
        cfg.effect.amplitude = v;
    }
    if let Some(v) = extract_json_num(body, "min") {
        cfg.effect.params.min_brightness = v;
    }
    if let Some(v) = extract_json_num(body, "max") {
        cfg.effect.params.max_brightness = v;
    }
    if let Some(v) = extract_json_num(body, "timingScale") {
        cfg.effect.timing_scale = v;
    }
    if let Some(curve) = extract_json_curve(body) {
        cfg.effect.curve = curve;
    }
    cfg.effect.sanitize();
}

fn extract_json_str<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let start_pat = match key {
        "ssid" => "\"ssid\":\"",
        "password" => "\"password\":\"",
        "hostname" => "\"hostname\":\"",
        "syncRole" => "\"syncRole\":\"",
        _ => return None,
    };
    let start = body.find(start_pat)? + start_pat.len();
    let rest = &body[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn extract_json_num(body: &str, key: &str) -> Option<f32> {
    let mut pat = heapless::String::<32>::new();
    let _ = write!(&mut pat, "\"{}\":", key);
    let start = body.find(pat.as_str())? + pat.len();
    let rest = &body[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn extract_json_curve(
    body: &str,
) -> Option<[flickering_led_driver::config::CurvePoint; flickering_led_driver::config::CURVE_POINT_COUNT]>
{
    let start = body.find("\"curve\":[")? + "\"curve\":[".len();
    let mut rest = &body[start..];
    let mut curve = [flickering_led_driver::config::CurvePoint::new(0.0, 0.0);
        flickering_led_driver::config::CURVE_POINT_COUNT];
    let last = flickering_led_driver::config::CURVE_POINT_COUNT - 1;
    for i in 0..flickering_led_driver::config::CURVE_POINT_COUNT {
        rest = rest.strip_prefix("{\"t\":")?;
        let t_end = rest.find(",\"v\":")?;
        curve[i].t = rest[..t_end].parse().ok()?;
        rest = &rest[t_end + 5..];
        let v_end = rest.find('}')?;
        curve[i].v = rest[..v_end].parse().ok()?;
        rest = &rest[v_end + 1..];
        if i != last {
            rest = rest.strip_prefix(',')?;
        }
    }
    Some(curve)
}

async fn respond_mode(socket: &mut embassy_net::tcp::TcpSocket<'_>, mode: Option<Mode>) {
    match mode {
        Some(mode) => {
            let mut cfg = get_current_config();
            cfg.effect.mode = mode;
            cfg.effect.params = flickering_led_driver::mode::ModeParams::for_mode(mode);
            stage_config(cfg);
            respond_config_snapshot(socket, cfg, false, true, None).await;
        }
        None => {
            write_response(
                socket,
                400,
                "application/json",
                "{\"ok\":false,\"error\":\"unknown mode\"}",
            )
            .await
        }
    }
}

async fn respond_config_snapshot(
    socket: &mut embassy_net::tcp::TcpSocket<'_>,
    current: LampConfig,
    persisted: bool,
    ok: bool,
    error: Option<&str>,
) {
    let json = build_config_json(current, get_saved_config(), ok, Some(persisted), error);
    respond(socket, "application/json", json.as_str()).await;
}

fn parse_mode(text: &str) -> Option<Mode> {
    if text.contains("Curve%20Editor")
        || text.contains("Curve Editor")
        || text.contains("CurveEditor")
    {
        Some(Mode::CurveEditor)
    } else if text.contains("Oil%20Lamp") || text.contains("Oil Lamp") || text.contains("OilLamp") {
        Some(Mode::OilLamp)
    } else if text.contains("Fireplace") {
        Some(Mode::Fireplace)
    } else if text.contains("Magical%20Crystal")
        || text.contains("Magical Crystal")
        || text.contains("Crystal")
    {
        Some(Mode::Crystal)
    } else if text.contains("Steady") {
        Some(Mode::Steady)
    } else if text.contains("Candle") {
        Some(Mode::Candle)
    } else {
        None
    }
}

async fn respond(socket: &mut embassy_net::tcp::TcpSocket<'_>, content_type: &str, body: &str) {
    write_response(socket, 200, content_type, body).await;
}

async fn write_response(
    socket: &mut embassy_net::tcp::TcpSocket<'_>,
    status: u16,
    content_type: &str,
    body: &str,
) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        411 => "Length Required",
        413 => "Content Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let mut header = heapless::String::<256>::new();
    let _ = write!(
        &mut header,
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\n\r\n",
        status,
        reason,
        content_type,
        body.len()
    );
    let _ = socket.write_all(header.as_bytes()).await;
    let _ = socket.write_all(body.as_bytes()).await;
}

#[panic_handler]
fn panic(panic: &core::panic::PanicInfo<'_>) -> ! {
    esp_println::println!("PANIC: {panic:?}");
    esp_hal::system::software_reset()
}
