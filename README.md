# flickering-led-driver

Realistic flicker controller for a 12 V flexible-LED-filament lamp, running
on an ESP32-C3. Produces a single-channel, 24 kHz, logic-level PWM signal
that a constant-current LED driver can use as a brightness reference.

The firmware is engine-only: the user picks a mode and a dim level, and the
flicker engine produces a smooth, organic brightness value in `0..=255`
that gets written to the PWM channel every tick. The actual current
regulation is left to the external driver hardware (PT4115, XL4015, Meanwell
LDD, or a custom board), so the firmware does not have to know what
hardware it ends up driving.

## Hardware

| Pin    | Direction | Notes |
|--------|-----------|-------|
| GPIO21 | Output    | PWM to the LED driver's DIM input. 24 kHz, push-pull, 3.3 V. |
| GPIO9  | Input     | BOOT button on most ESP32-C3 dev boards. Internal pull-up, active-low. |

Power: the LEDs are powered separately from a 12 V rail. The ESP32-C3 is
typically powered over USB during development. The two power domains share
ground only — the ESP32 does not see 12 V.

## Quick start

```bash
# Build and flash (uses /dev/ttyACM0 by default)
./firmware/flash.sh

# Or pass an alternate port
./firmware/flash.sh /dev/ttyUSB0

# Supply the hostname explicitly if you don't want the default
./firmware/flash.sh --hostname filament-lamp

# Or set it via the environment
LAMP_HOSTNAME=filament-lamp ./firmware/flash.sh

# Watch the boot log and periodic heartbeats. The `--chip esp32c3`
# flag tells espflash to use the C3 ROM stub (the dev board's
# built-in USB-Serial/JTAG). The `--port` flag selects which serial
# device to open; on this host the in-tree C3 enumerates as
# /dev/ttyACM0, but the right path depends on the host's USB layout
# (Linux: /dev/ttyACM* or /dev/ttyUSB*; macOS: /dev/cu.usbmodem*).
# Inside the monitor, `Ctrl+R` resets the chip, `Ctrl+C` exits.
espflash monitor --chip esp32c3 --port /dev/ttyACM0
```

After flashing, re-plug the board (or hit the reset button) and you should
see on the USB serial:

```
INFO - pins: LED_PWM=GPIO21 -> driver DIM, BUTTON=GPIO9 -> GND (active-low, internal pull-up)
INFO - boot: mode=Candle dim=0.78 dim_step_idx=2 seed=0x38b5fd43
INFO - tick: mode=Candle dim=0.78 raw=0.73 out=0.21 duty=21%
INFO - tick: mode=Candle dim=0.78 raw=0.74 out=0.22 duty=22%
...
```

The first `pins:` line is a sanity check — it tells you which GPIOs
the firmware was actually compiled against, so if you move the
button or PWM output you can verify the boot log matches your
wiring before powering the LED rail. The numbers come from the
`PIN_LED_PWM` and `PIN_BUTTON` consts in `firmware/src/main.rs`.

`raw` is the linear flicker value, `out` is the gamma-corrected value, and
`duty` is the actual PWM duty cycle being sent to the LEDC peripheral.

## Build from scratch (no scripts)

The `firmware/flash.sh` wrapper handles PATH and the linker for you, but if you
want to drive `cargo` yourself:

```bash
# 1) Get the linker on PATH
export PATH="/home/jonas/.espressif/tools/riscv32-esp-elf/esp-13.2.0_20230928/riscv32-esp-elf/bin:$PATH"

# 2) Build (the esp rust toolchain + cargo config handles the rest)
cargo build --release

# 3) Flash
espflash flash --chip esp32c3 --port /dev/ttyACM0 \
  target/riscv32imc-unknown-none-elf/release/flickering-led-driver
```

## Host unit tests

The flicker / gamma / dim / mode logic is pure-Rust and host-testable.
Run them with the included wrapper:

```bash
cd firmware
./test.sh
```

The wrapper uses the stable Rust toolchain (`cargo +stable`) because the
`esp` toolchain ships a custom `core` that conflicts with the system
`core` on x86_64 hosts. 15 tests cover the engine's invariants:

- Candle output stays within its brightness window
- Steady mode is constant and centred
- Different modes produce different spreads (Fireplace widest, OilLamp narrowest)
- Gamma is monotonic, in `[0, 1]`, and pulls the low end toward zero
- Dim curves are bounded, symmetric, and darken at the low end
- Dim animator reaches its target and re-ramps from the current value

## Modes

The engine ships with five preset modes, each with its own layered-noise
parameters, brightness window, and rare-event probabilities. Tweak them
in `firmware/src/mode.rs`.

| # | Name              | Character |
|---|-------------------|-----------|
| 0 | Candle            | Default. Gentle, mid-window, occasional dips and small flares. |
| 1 | Oil Lamp          | More restrained, slower, deeper hues (45–90 % window). |
| 2 | Fireplace         | Aggressive, large excursions, frequent flares, full 35–100 % window. |
| 3 | Magical Crystal   | Slow ethereal pulse, long quiet periods, gentle flares, violet-leaning. |
| 4 | Steady            | No flicker. Output is held at the midpoint of the configured window. |

## Configuration

All tunables live in `firmware/src/`. The most common ones:

- `firmware/src/mode.rs` — per-mode parameters: `min_brightness`,
  `max_brightness`, slow/medium/fast periods and amplitudes,
  `flare_per_s`, `dip_per_s`, etc.
- `firmware/src/gamma.rs` — `GAMMA` constant (default `2.8`) and the
  `DimCurve` enum (Linear, Quadratic, Cubic, EaseInOut).
- `firmware/src/main.rs` — `DIM_STEPS` (the values long-press cycles
  through), `DIM_RAMP_S` (ramp duration), `PWM_FREQUENCY_HZ`.

Editing `mode.rs` and rebuilding is the typical way to tune a mode to
taste. The boot log and `info!` calls make it easy to see what changed.

## User controls (single button)

The BOOT button on GPIO9 controls everything. All actions persist to
internal flash so the lamp remembers its state across power cycles.

| Action | Behaviour |
|--------|-----------|
| **Short press** | Cycle to the next mode (Candle → OilLamp → Fireplace → Crystal → Steady → Candle). The boot log prints the new mode. |
| **Long press** (≥ 600 ms) | Advance to the next dim step. The default ladder is `[30, 60, 110, 160, 210, 255]` of 0..=255. Each press ramps the new value over 0.6 s. |
| **Double-tap** (two short presses within 350 ms) | Reset to defaults: Candle mode, mid dim, gentle ease curve. |

The debounce window is 25 ms, the long-press threshold is 600 ms, and the
double-tap window is 350 ms. See `firmware/src/button.rs` to change them.

## Output signal

The PWM is configured for 24 kHz at 10-bit hardware resolution. The
firmware writes a duty cycle in `0..=100` percent (the LEDC public API
takes a `u8` percent). With the gamma 2.8 applied to the engine output:

- 50 % engine output → ~22 % PWM duty (very dim)
- 80 % engine output → ~60 % PWM duty
- 100 % engine output → 100 % PWM duty

If you swap drivers and the linear range is different, edit `GAMMA` in
`firmware/src/gamma.rs` rather than touching the engine.

## Future driver compatibility

The firmware is hardware-agnostic on the LED side. To swap to a different
driver (PT4115 with proper level shifting, XL4015 in CC mode, Meanwell LDD,
or a custom board), the only thing that has to match is the logic-level
PWM input range (3.3 V CMOS) and the maximum safe frequency. 24 kHz is
safely above any of these drivers' minimum and below the GPIO's max slew
rate.

If a future driver needs analog control instead of PWM, replace the
`channel0.set_duty(...)` call in the main loop with the appropriate DAC
write. The rest of the engine does not have to change.

## What the project learned

- The PT4115's DIM pin is **not** 12 V tolerant. It accepts logic-level
  PWM (3.3 V / 5 V). Feeding it 12 V destroyed the module in testing.
- A constant-current driver does not need a high PWM frequency. 24 kHz
  is a good compromise: above the filament's thermal time constant so
  there's no visible beat, and below the GPIO's max slew so the edges
  stay clean.
- The medium-frequency band needs at least two detuned partials to
  avoid a visible repeating pattern. A single sine at 5 Hz looks like a
  sine wave; three sines with incommensurate periods look like
  turbulence.

## Toolchain

- Rust: `esp` toolchain (nightly with embedded RISC-V support)
- `esp-hal` 1.1.1
- `esp-storage` 0.9.0
- `esp-bootloader-esp-idf` 0.5.0
- `esp-println` 0.17.0
- `ldproxy` not needed (we use `riscv32-esp-elf-gcc` directly)
- Toolchain locations: `~/.rustup/toolchains/esp/`,
  `~/.espressif/tools/riscv32-esp-elf/...`

## Web UI and WiFi plan

The first web UI lives in `firmware/web/`. It is a static, dependency-free
control panel with:

- effect selection, including the new **Curve Editor** effect;
- sliders for speed, amplitude, min/max brightness, and timing scale;
- a draggable dim-curve editor with Warm Breath, Slow Heartbeat, and Casino
  Neon presets;
- a pink LED-filament preview rendered locally in the browser;
- hostname, WiFi SSID/password, and sync role controls.

Flash-time WiFi defaults are compiled in through environment variables. You
can override them either with CLI flags or with `LAMP_*` env vars. The script
defaults to the requested network:

```bash
LAMP_WIFI_SSID=casino LAMP_WIFI_PASSWORD=casino0805 \
  LAMP_HOSTNAME=filament-lamp ./firmware/flash.sh
```

Equivalent CLI form:

```bash
./firmware/flash.sh --ssid casino --password casino0805 --hostname filament-lamp
```

The boot log now prints the compiled SSID and hostname so you can check that
the lamp came alive with the expected identity before adding the HTTP server.

For eight lamps on the same WiFi, configure exactly one lamp as **Main** and the
others as **Follower** in the UI. The intended sync model is: the main lamp
broadcasts a compact effect clock/config packet; followers keep their local PWM
loop but phase-lock to the main clock, so visible effects match without making
lamp output depend on continuous HTTP polling.

### OTA flashing

The firmware now exposes a raw firmware upload endpoint at `POST /api/ota`.
Upload a release `.bin` from the web UI and the lamp writes it into the next OTA
slot, marks that slot bootable, and reboots.

`firmware/flash.sh` also flashes an OTA-capable partition table and boots the
factory slot, so the very first USB flash already prepares the device for
subsequent WiFi updates.

For a one-command upload from the host, use:

```bash
./firmware/ota.sh http://filament-lamp.local
```

### WASM for the Web UI?

Yes, it is fine because WASM would run in the phone/laptop browser, not on the
ESP32-C3. For this firmware I started with plain JavaScript because it avoids a
second build artifact and is much smaller to serve from flash. If the curve
editor grows complex, moving only the browser-side editor/preview logic to WASM
is a good next step.

### MikroTik dynamic DNS

The `firmware/flash.sh` script resolves the lamp's hostname via the default
gateway's DNS (the MikroTik router). To make this work automatically
for every device on the network, the router runs a small RouterOS
script that syncs DHCP hostnames to DNS static entries.

**Setup** (one-time, on the router):

```bash
# Upload the script
scp firmware/mikrotik-dynamic-dns.rsc admin@192.168.88.1:/dynamic-dns-sync.rsc

# SSH in and import + schedule it
ssh admin@192.168.88.1
/import file-name=dynamic-dns-sync.rsc
/system scheduler add name=dynamic-dns-sync interval=60s \
  on-event="/import file-name=dynamic-dns-sync.rsc"
```

The script runs every 60 seconds. For every bound DHCP lease that
has a hostname, it creates two DNS static entries on the router:

- `hostname` -> IP (e.g. `filament-lamp` -> `192.168.88.131`)
- `hostname.home.arpa` -> IP (e.g. `filament-lamp.home.arpa` -> `192.168.88.131`)

Entries are idempotent -- the script won't create duplicates, and it
updates IPs if a lease changes. DHCP bindings stay dynamic (no static
MAC-to-IP mapping needed).

**How `flash.sh` resolves hostnames**: the script queries the
default gateway's DNS directly (`nslookup` / `dig @gateway`), then
falls back to NSS/avahi mDNS. When the system resolver routes
through a VPN (e.g. Tailscale), `curl --resolve` is used to bypass
it and hit the LAN DNS directly.

**If DNS still does not resolve from your laptop**: prefer the
`*.local` name in a browser:

```bash
http://filament-lamp-1.local/
```

That form uses mDNS, so the lamp answers it directly without needing
router DNS. Bare `http://filament-lamp/` only works on clients that are
configured to forward single-label names to the LAN DNS. If you just
changed the RouterOS sync script, re-import it on the router first so
the `home.arpa` record exists too.

To verify the router entries directly from the LAN side:

```bash
nslookup filament-lamp 192.168.88.1
dig +short @192.168.88.1 filament-lamp A
```

If those commands resolve but `http://filament-lamp/` does not, the
problem is on the client resolver path rather than in RouterOS. For
the mDNS path, `getent hosts filament-lamp-1.local` should resolve to
the lamp's IP and `curl http://filament-lamp-1.local/` should return
the control page.
