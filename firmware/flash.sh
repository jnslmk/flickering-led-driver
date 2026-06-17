#!/usr/bin/env bash
# Build, flash, and verify the LED firmware is reachable on the network.
#
# After `espflash` writes the image, this script opens a monitor with a
# bounded timeout, scrapes the boot log for the IP/hostname lines the
# firmware prints, and then `curl`s the device by both IP and DNS name.
#
# Usage:
#   ./flash.sh [port] [--ssid S] [--password P] [--hostname H]
#              [--monitor-timeout S] [--no-monitor] [--no-probe] [--help]
#
# WiFi/hostname defaults can also be passed via env (LAMP_WIFI_SSID,
# LAMP_WIFI_PASSWORD, LAMP_HOSTNAME). CLI flags override env.
#
# The host-side `curl` probe resolves the hostname via the default
# gateway's DNS (the MikroTik router has static entries for each lamp).
# Falls back to mDNS/NSS if DNS resolution fails.

set -euo pipefail
cd "$(dirname "$0")"

PORT="/dev/ttyACM0"
SSID="${LAMP_WIFI_SSID:-casino}"
PASSWORD="${LAMP_WIFI_PASSWORD:-casino0805}"
HOSTNAME="${LAMP_HOSTNAME:-filament-lamp}"
MONITOR_TIMEOUT_S=20
RUN_MONITOR=1
RUN_PROBE=1
PROBE_TIMEOUT_S=3

print_help() {
    sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'
    exit 0
}

# Parse: optional first positional = port, then long flags.
positional=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --port)             PORT="$2"; shift 2 ;;
        --port=*)           PORT="${1#*=}"; shift ;;
        --ssid)             SSID="$2"; shift 2 ;;
        --ssid=*)           SSID="${1#*=}"; shift ;;
        --password)         PASSWORD="$2"; shift 2 ;;
        --password=*)       PASSWORD="${1#*=}"; shift ;;
        --hostname)         HOSTNAME="$2"; shift 2 ;;
        --hostname=*)       HOSTNAME="${1#*=}"; shift ;;
        --monitor-timeout)  MONITOR_TIMEOUT_S="$2"; shift 2 ;;
        --monitor-timeout=*) MONITOR_TIMEOUT_S="${1#*=}"; shift ;;
        --probe-timeout)    PROBE_TIMEOUT_S="$2"; shift 2 ;;
        --probe-timeout=*)  PROBE_TIMEOUT_S="${1#*=}"; shift ;;
        --no-monitor)       RUN_MONITOR=0; shift ;;
        --no-probe)         RUN_PROBE=0; shift ;;
        -h|--help)          print_help ;;
        --)                 shift; while [[ $# -gt 0 ]]; do positional+=("$1"); shift; done ;;
        -*)                 echo "error: unknown flag: $1" >&2; exit 2 ;;
        *)
            # First positional wins as port; extras are an error so we
            # don't silently swallow typos.
            if [[ ${#positional[@]} -eq 0 && "$1" != "-"* && -e "$1" ]]; then
                positional+=("$1")
            else
                echo "error: unexpected argument: $1" >&2
                exit 2
            fi
            shift
            ;;
    esac
done
if [[ ${#positional[@]} -gt 0 ]]; then
    PORT="${positional[0]}"
fi

# Re-export the env vars the firmware reads at build time. CLI > env.
export LAMP_WIFI_SSID="$SSID"
export LAMP_WIFI_PASSWORD="$PASSWORD"
export LAMP_HOSTNAME="$HOSTNAME"

ESP_TOOLS="/home/jonas/.espressif/tools/riscv32-esp-elf/esp-13.2.0_20230928/riscv32-esp-elf/bin"
ESP_CLANG="/home/jonas/.rustup/toolchains/esp/xtensa-esp32-elf-clang/esp-20.1.1_20250829/esp-clang/bin"
export PATH="${ESP_TOOLS}:${ESP_CLANG}:${PATH}"

echo "==> building release firmware for SSID=$LAMP_WIFI_SSID HOSTNAME=$LAMP_HOSTNAME"
cargo build --release

BIN="target/riscv32imc-unknown-none-elf/release/flickering-led-driver"
if [[ ! -f "$BIN" ]]; then
    echo "error: build did not produce $BIN" >&2
    exit 1
fi

PARTITIONS="partitions.csv"
if [[ ! -f "$PARTITIONS" ]]; then
    echo "error: missing $PARTITIONS" >&2
    exit 1
fi

echo "==> flashing OTA-ready factory image to $PORT"
espflash flash \
    --chip esp32c3 \
    --port "$PORT" \
    --partition-table "$PARTITIONS" \
    --target-app-partition factory \
    "$BIN"

if [[ $RUN_MONITOR -eq 0 ]]; then
    echo "==> --no-monitor: skipping post-flash capture and probe."
    echo "==> To see IP/hostname, run:"
    echo "       espflash monitor --chip esp32c3 --port \"$PORT\""
    exit 0
fi

echo "==> capturing boot log for ${MONITOR_TIMEOUT_S}s (reset the board if it doesn't restart)"

# Run the monitor with a hard timeout. We strip the espflash status
# lines so only the firmware's own `INFO -`/`WARN -` lines survive.
MONITOR_LOG="$(mktemp)"
trap 'rm -f "$MONITOR_LOG"' EXIT

# `timeout` returns 124 on expiry; we treat that as success (we got
# some time on the wire). Any other non-zero is an espflash error.
set +e
timeout --preserve-status "$MONITOR_TIMEOUT_S" \
    espflash monitor --chip esp32c3 --port "$PORT" \
        --non-interactive --before default-reset --after hard-reset \
        >"$MONITOR_LOG" 2>&1
monitor_status=$?
set -e

# Drop espflash's own status lines (they start with a timestamp in
# brackets) so we only echo firmware output.
FIRMWARE_LOG="$(grep -E '^(INFO|WARN|ERROR) - ' "$MONITOR_LOG" || true)"
if [[ -n "$FIRMWARE_LOG" ]]; then
    echo "---- boot log ----"
    echo "$FIRMWARE_LOG"
    echo "------------------"
fi

# Pull the IP out of `wifi: got ip=A.B.C.D/P ... hostname=NAME ...`
# or fall back to the `wifi defaults:` line for the hostname if DHCP
# hasn't completed yet.
DEVICE_IP=""
DEVICE_HOSTNAME="$LAMP_HOSTNAME"

if [[ -n "$FIRMWARE_LOG" ]]; then
    got_line="$(echo "$FIRMWARE_LOG" | grep -m1 '^INFO - wifi: got ip=' || true)"
    if [[ -n "$got_line" ]]; then
        DEVICE_IP="${got_line#*ip=}"
        DEVICE_IP="${DEVICE_IP%% *}"
        DEVICE_IP="${DEVICE_IP%%/*}"
        DEVICE_HOSTNAME="$(echo "$got_line" | sed -n 's/.*hostname=\([^ ]*\).*/\1/p')"
    fi
    # The defaults line is the only source of the hostname if WiFi
    # never connects. Prefer it as a fallback.
    if [[ -z "$DEVICE_HOSTNAME" || "$DEVICE_HOSTNAME" == "$LAMP_HOSTNAME" ]]; then
        defaults_line="$(echo "$FIRMWARE_LOG" | grep -m1 '^INFO - wifi defaults:' || true)"
        if [[ -n "$defaults_line" ]]; then
            h="$(echo "$defaults_line" | sed -n 's/.*hostname=\([^ ]*\).*/\1/p')"
            if [[ -n "$h" ]]; then DEVICE_HOSTNAME="$h"; fi
        fi
    fi
fi

echo
if [[ -n "$DEVICE_IP" ]]; then
    echo "==> device is online:"
    echo "    ip       = $DEVICE_IP"
    echo "    hostname = $DEVICE_HOSTNAME"
    echo "    url ip   = http://$DEVICE_IP/"
    echo "    url name = http://$DEVICE_HOSTNAME/"
else
    echo "==> device did not print 'wifi: got ip=' within ${MONITOR_TIMEOUT_S}s."
    echo "    last seen hostname: $DEVICE_HOSTNAME"
    echo "    tail the monitor with:"
    echo "       espflash monitor --chip esp32c3 --port \"$PORT\""
    if [[ $RUN_PROBE -eq 1 ]]; then exit 1; fi
fi

if [[ $RUN_PROBE -eq 0 ]]; then
    exit 0
fi

# Probe an endpoint. We time out aggressively so the script never
# hangs on a device that came up but isn't serving yet.
#
# Usage: probe LABEL URL [RESOLVED_IP]
# When RESOLVED_IP is given, curl --resolve is used to bypass the
# system resolver (which may route through a VPN instead of the LAN).
probe() {
    local label="$1" url="$2" resolved_ip="${3:-}"
    local curl_args=(-sS --max-time "$PROBE_TIMEOUT_S" -o /dev/null)
    if [[ -n "$resolved_ip" ]]; then
        local host
        host="$(echo "$url" | sed -n 's|https\?://\([^/:]*\).*|\1|p')"
        curl_args+=(--resolve "${host}:80:${resolved_ip}")
    fi
    local code
    code="$(curl "${curl_args[@]}" -w '%{http_code}' "$url" 2>/dev/null || echo "000")"
    case "$code" in
        2??|3??) echo "    [OK ] $label ($url) -> HTTP $code" ;;
        000)     echo "    [ERR] $label ($url) -> connection failed/timeout" ;;
        *)       echo "    [ERR] $label ($url) -> HTTP $code" ;;
    esac
}

echo "==> probing device..."
if [[ -n "$DEVICE_IP" ]]; then
    probe "by ip" "http://$DEVICE_IP/"
fi

# Hostname resolution: query the default gateway's DNS directly (the
# MikroTik router has static entries for each lamp hostname). The
# browser-friendly form uses a real DNS suffix (`home.arpa`) so the
# client resolver actually sends the query to unicast DNS. Falls back
# to NSS/avahi mDNS if router DNS is unavailable.
DNS_IP=""
DNS_IP_FQDN=""
DNS_IP_SHORT=""
MDNS_IP=""
GW="$(ip -4 route show default 2>/dev/null \
    | awk '{for(i=1;i<=NF;i++) if($i=="via") print $(i+1); exit}')"
DNS_DOMAIN="${LAMP_DNS_DOMAIN:-home.arpa}"
DEVICE_DNS_NAME="$DEVICE_HOSTNAME"
if [[ "$DEVICE_DNS_NAME" != *.* ]]; then
    DEVICE_DNS_NAME="$DEVICE_DNS_NAME.$DNS_DOMAIN"
fi
DEVICE_MDNS_NAME="${DEVICE_HOSTNAME}.local"

if [[ -n "$GW" ]] && command -v nslookup >/dev/null 2>&1; then
    DNS_IP_FQDN="$(nslookup "$DEVICE_DNS_NAME" "$GW" 2>/dev/null \
              | awk '/^Address:/{addr=$2} END{print addr}')"
fi
if [[ -z "$DNS_IP" ]] && [[ -n "$GW" ]] && command -v nslookup >/dev/null 2>&1; then
    DNS_IP_SHORT="$(nslookup "$DEVICE_HOSTNAME" "$GW" 2>/dev/null \
              | awk '/^Address:/{addr=$2} END{print addr}')"
fi
if [[ -z "$DNS_IP" ]] && command -v dig >/dev/null 2>&1 && [[ -n "$GW" ]]; then
    DNS_IP_FQDN="${DNS_IP_FQDN:-$(dig +short "@$GW" "$DEVICE_DNS_NAME" A 2>/dev/null | head -1)}"
fi
if [[ -z "$DNS_IP" ]] && command -v dig >/dev/null 2>&1 && [[ -n "$GW" ]]; then
    DNS_IP_SHORT="${DNS_IP_SHORT:-$(dig +short "@$GW" "$DEVICE_HOSTNAME" A 2>/dev/null | head -1)}"
fi
DNS_IP="${DNS_IP_FQDN:-$DNS_IP_SHORT}"
# Fallback: try NSS / avahi (mDNS)
if [[ -z "$DNS_IP" ]]; then
    DNS_IP="$(getent ahosts "$DEVICE_DNS_NAME" 2>/dev/null \
               | awk 'NR==1{print $1; exit}')"
fi
if [[ -z "$DNS_IP" ]]; then
    DNS_IP="$(getent ahosts "$DEVICE_HOSTNAME" 2>/dev/null \
               | awk 'NR==1{print $1; exit}')"
fi
if [[ -z "$DNS_IP" ]] && command -v avahi-resolve >/dev/null 2>&1; then
    DNS_IP="$(avahi-resolve -n "$DEVICE_DNS_NAME" 2>/dev/null \
               | awk '{print $2; exit}')"
fi
if [[ -n "$DNS_IP" ]]; then
    echo "    dns:   $DEVICE_DNS_NAME -> $DNS_IP"
    if [[ -z "$DNS_IP_FQDN" && -n "$DNS_IP_SHORT" ]]; then
        echo "    note:  router does not yet have $DEVICE_DNS_NAME; re-import firmware/mikrotik-dynamic-dns.rsc"
    fi
else
    echo "    dns:   $DEVICE_DNS_NAME did not resolve"
fi
probe "by hostname" "http://$DEVICE_DNS_NAME/" "$DNS_IP"

if [[ -n "$DEVICE_MDNS_NAME" ]]; then
    if [[ -n "$GW" ]] && command -v nslookup >/dev/null 2>&1; then
        MDNS_IP="$(nslookup "$DEVICE_MDNS_NAME" "$GW" 2>/dev/null \
                   | awk '/^Address:/{addr=$2} END{print addr}')"
    fi
    if [[ -z "$MDNS_IP" ]]; then
        MDNS_IP="$(getent ahosts "$DEVICE_MDNS_NAME" 2>/dev/null \
                   | awk 'NR==1{print $1; exit}')"
    fi
    if [[ -z "$MDNS_IP" ]] && command -v avahi-resolve >/dev/null 2>&1; then
        MDNS_IP="$(avahi-resolve -n "$DEVICE_MDNS_NAME" 2>/dev/null \
                   | awk '{print $2; exit}')"
    fi
    if [[ -n "$MDNS_IP" ]]; then
        echo "    mdns:  $DEVICE_MDNS_NAME -> $MDNS_IP"
    else
        echo "    mdns:  $DEVICE_MDNS_NAME did not resolve"
    fi
    probe "by mdns" "http://$DEVICE_MDNS_NAME/" "$MDNS_IP"
fi

# If DNS resolved an IP that disagrees with the DHCP IP, flag it.
if [[ -n "$DEVICE_IP" && -n "$DNS_IP" && "$DEVICE_IP" != "$DNS_IP" ]]; then
    echo "==> note: DNS IP ($DNS_IP) differs from DHCP IP ($DEVICE_IP)"
fi
