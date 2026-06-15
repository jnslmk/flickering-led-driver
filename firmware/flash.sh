#!/usr/bin/env bash
# Build the firmware and flash it to the connected ESP32-C3.
#
# `cargo run --release` would also work, but on this host the linker
# (`riscv32-esp-elf-gcc`) is not on PATH by default, and the build
# needs the espressif tools on PATH for clang. This script handles
# both, then defers to `espflash` for the actual write.
#
# Usage: ./flash.sh [port]
#   port: serial port for the dev board (default /dev/ttyACM0)

set -euo pipefail
cd "$(dirname "$0")"

PORT="${1:-/dev/ttyACM0}"

ESP_TOOLS="/home/jonas/.espressif/tools/riscv32-esp-elf/esp-13.2.0_20230928/riscv32-esp-elf/bin"
ESP_CLANG="/home/jonas/.rustup/toolchains/esp/xtensa-esp32-elf-clang/esp-20.1.1_20250829/esp-clang/bin"
export PATH="${ESP_TOOLS}:${ESP_CLANG}:${PATH}"

echo "==> building release firmware"
cargo build --release

BIN="target/riscv32imc-unknown-none-elf/release/flickering-led-driver"
if [[ ! -f "$BIN" ]]; then
    echo "error: build did not produce $BIN" >&2
    exit 1
fi

echo "==> flashing to $PORT"
espflash flash --chip esp32c3 --port "$PORT" "$BIN"
echo "==> done. Re-plug the device to see the boot log, or run:"
echo "       espflash monitor --chip esp32c3 --port \"$PORT\""
