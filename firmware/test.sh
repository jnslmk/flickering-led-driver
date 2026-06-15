#!/usr/bin/env bash
# Run the host-side engine unit tests.
#
# The `esp` rust toolchain (used for device builds) ships a custom
# `core` that conflicts with the system `core` on the host, so we
# explicitly use the stable toolchain. This keeps the same Cargo
# workspace but builds the test binary with stock core.

set -euo pipefail
cd "$(dirname "$0")"

cargo +stable test \
  --target x86_64-unknown-linux-gnu \
  --no-default-features \
  --features=host
