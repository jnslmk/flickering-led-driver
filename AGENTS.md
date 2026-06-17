# AGENTS.md — flickering-led-driver

Short guidance for agents working in this repo.

## Project at a glance

ESP32-C3 firmware for a flickering LED filament lamp. The firmware drives a
24 kHz PWM signal for a constant-current LED driver, with a button and WiFi
web UI for control.

## Important paths

- `firmware/src/main.rs` — app entry, WiFi, HTTP server, main loop
- `firmware/src/{config,storage,flicker,mode,dim,gamma,button}.rs` — core logic
- `firmware/web/` — static web UI
- `firmware/tests/` — host-side unit tests
- `firmware/flash.sh` — build/flash/probe helper

## Working setup

- Target: `riscv32imc-unknown-none-elf`
- Build/flash from `firmware/` with `./flash.sh`
- Host tests: `./test.sh` or `cargo +stable test --features=host`

## Must-remember gotchas

- Call `controller.set_max_tx_power(30)` after `wifi_new()` and before the
  first WiFi connect.
- Use `#[esp_rtos::main]`, not `#[main]`.
- Keep the esp-radio compatibility symbols in `main.rs` if they are still
  required by the current dependency set.
- Preserve the dev-profile `opt-level = 3` overrides for esp-radio and
  esp-wifi-sys-esp32c3.

## Networking

- WiFi credentials and hostname come from `LAMP_WIFI_SSID`,
  `LAMP_WIFI_PASSWORD`, and `LAMP_HOSTNAME`.
- Hostname resolution relies on router DNS; mDNS is intentionally not used.
- The earlier full mDNS attempt did not fit in ESP32-C3 RAM/flash budget.
  If browser-friendly hostnames are needed again, prefer a very small custom
  responder or router-side DNS sync instead of pulling in a heavier mDNS stack.

## Persistence and API

- Flash persistence uses the last 4 KB sector in the FLK2 format.
- HTTP API:
  - `GET /api/config`
  - `PUT /api/config`
  - `GET /api/effect?mode=...`

## Before changing behavior

- Run host tests when touching flicker, gamma, dim, or mode logic.
- Use `flash.sh` to validate firmware changes on hardware when relevant.
