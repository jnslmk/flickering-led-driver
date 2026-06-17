#!/usr/bin/env bash
# Build a release OTA image and upload it to a lamp's /api/ota endpoint.
#
# Usage:
#   ./ota.sh http://filament-lamp.local
#   ./ota.sh http://192.168.1.42
#
# The script takes a base URL only; it appends /api/ota automatically.

set -euo pipefail
cd "$(dirname "$0")"

if [[ $# -ne 1 ]]; then
    echo "usage: $0 <lamp-url>" >&2
    echo "example: $0 http://filament-lamp.local" >&2
    exit 2
fi

LAMP_URL="${1%/}"
if [[ "$LAMP_URL" != http://* && "$LAMP_URL" != https://* ]]; then
    LAMP_URL="http://$LAMP_URL"
fi
UPLOAD_URL="${LAMP_URL%/}/api/ota"

mkdir -p .codex-tmp

ESP_TOOLS="/home/jonas/.espressif/tools/riscv32-esp-elf/esp-13.2.0_20230928/riscv32-esp-elf/bin"
ESP_CLANG="/home/jonas/.rustup/toolchains/esp/xtensa-esp32-elf-clang/esp-20.1.1_20250829/esp-clang/bin"
export PATH="${ESP_TOOLS}:${ESP_CLANG}:${PATH}"

echo "==> building release firmware"
cargo build --release

ELF="target/riscv32imc-unknown-none-elf/release/flickering-led-driver"
if [[ ! -f "$ELF" ]]; then
    echo "error: build did not produce $ELF" >&2
    exit 1
fi

IMAGE="$(mktemp .codex-tmp/ota-upload.XXXXXX.bin)"
trap 'rm -f "$IMAGE"' EXIT

echo "==> generating OTA image"
espflash save-image \
    --chip esp32c3 \
    "$ELF" \
    "$IMAGE"

echo "==> uploading to $UPLOAD_URL"
response="$(curl -fsS \
    -H 'content-type: application/octet-stream' \
    --data-binary @"$IMAGE" \
    "$UPLOAD_URL")"
printf '%s\n' "$response"
