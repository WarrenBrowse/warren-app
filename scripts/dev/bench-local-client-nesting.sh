#!/usr/bin/env bash
# What nesting costs a local Warren SDK client (warren-proxy) beside the
# connected desktop app, and so what a local client session of its own
# (docs/local-client-sessions.md) could gain. Run it on a fast link: on a
# 5 Mbit/s one (2026-12-06) the link hid any cost.
#
# Six paths, each measured with RUNS downloads and 5 small HTTPS requests:
#
#   app connected to SAME     app-tunnel       plain curl, carried by the app
#                             nested-same      proxy on SAME, inside the app's tunnel
#                             nested-other     proxy on OTHER, inside the app's tunnel
#   app disconnected          physical         plain curl, no tunnel
#                             alone-same       proxy on SAME, on the physical link
#                             alone-other      proxy on OTHER, on the physical link
#
# `alone-same` is the data path a local client session would take (one
# encapsulation, the physical link), so `nested-same` against `alone-same` is
# its whole gain. The proxy runs as shipped: a dial carried inside the system
# tunnel starts at 1200 bytes by itself since warren-sdk-rs #5 (2c44710);
# `--nested-mtu 1200` gives an older build WARREN_TUNNEL_INITIAL_MTU=1200, as
# a supervisor that sees a system VPN does. A download that did not complete
# (an error, a timeout, a short body) is left out of the median, and the
# table says how many were kept.
#
# Prerequisites: the app connected to the exit named by --same (the script
# checks it is Connected, not where), a warren-proxy that nests its dial
# (warren-sdk-rs #5 or later: an older one never comes up on SAME while the
# app is connected), and a wallet used by nothing else during the run: each
# proxy holds one of its 5 sessions.
#
# Safe by construction: the app is disconnected for the second half only, a
# trap reconnects it, and an independent watchdog reconnects it even if this
# script is killed. Nothing printed carries an address: the egress is read as
# Cloudflare's `loc` and `colo`.
#
# Usage: scripts/dev/bench-local-client-nesting.sh <--prod|--beta|--staging> \
#   --proxy <warren-proxy> --mnemonic-file <file> --same <cc/city> \
#   --other <cc/city> [--size <bytes>] [--runs <n>] [--yes]
set -uo pipefail
# Decimal points, whatever the operator's locale: the medians sort numbers.
export LC_ALL=C
# Each path is what its name says: a proxy inherited from the shell (a
# supervisor that routes the operator's own tools) would carry the plain ones.
unset http_proxy https_proxy HTTP_PROXY HTTPS_PROXY all_proxy ALL_PROXY

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=../utils/product-env.sh
source "$REPO_ROOT/scripts/utils/product-env.sh"

usage() {
    cat <<EOF
What nesting costs a local Warren SDK client beside the connected app.

Usage: $(basename "$0") <--prod|--beta|--staging> --proxy <warren-proxy> \\
    --mnemonic-file <file> --same <cc/city> --other <cc/city> \\
    [--size <bytes>] [--runs <n>] [--nested-mtu <bytes>] [--yes]

  --proxy          the warren-proxy binary to measure (a build with the
                   environment of the app's daemon)
  --mnemonic-file  a wallet used by nothing else during the run
  --same           the exit the app is connected to, as WARREN_EXITS takes it
  --other          another exit
  --size           bytes per download (default 100000000)
  --runs           downloads per path (default 3)
  --nested-mtu     WARREN_TUNNEL_INITIAL_MTU for the nested proxies only
                   (default: none, the build's own choice)
  --yes            do not ask before disconnecting the app

Env overrides: WARREN_CLI (CLI to drive), WARREN_RPC_SOCKET_PATH,
BENCH_UP_TIMEOUT (seconds a proxy has to come up, default 120).
EOF
}

ENV_FLAG=""
PROXY=""
MNEMONIC=""
SAME=""
OTHER=""
SIZE=100000000
RUNS=3
NESTED_MTU=""
YES=0
while [ $# -gt 0 ]; do
    if warren_env_flag "$1"; then
        ENV_FLAG="$WARREN_ENV_FLAG"
        shift
        continue
    fi
    case "$1" in
        --proxy) PROXY="${2:-}"; shift 2 ;;
        --mnemonic-file) MNEMONIC="${2:-}"; shift 2 ;;
        --same) SAME="${2:-}"; shift 2 ;;
        --other) OTHER="${2:-}"; shift 2 ;;
        --size) SIZE="${2:-}"; shift 2 ;;
        --runs) RUNS="${2:-}"; shift 2 ;;
        --nested-mtu) NESTED_MTU="${2:-}"; shift 2 ;;
        --yes) YES=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *)
            usage >&2
            printf '\nerror: unknown argument: %s\n' "$1" >&2
            exit 1
            ;;
    esac
done
warren_env_require "$ENV_FLAG"
for need in PROXY MNEMONIC SAME OTHER; do
    if [ -z "${!need}" ]; then
        usage >&2
        printf '\nerror: --%s is required\n' "$(echo "$need" | tr '[:upper:]' '[:lower:]')" >&2
        exit 1
    fi
done
[ -x "$PROXY" ] || { echo "error: $PROXY is not executable" >&2; exit 1; }
[ -r "$MNEMONIC" ] || { echo "error: $MNEMONIC is not readable" >&2; exit 1; }

W="${WARREN_CLI:-/usr/local/bin/$(warren_env_cli_name "$WARREN_PRODUCT_ENV")}"
export WARREN_RPC_SOCKET_PATH="${WARREN_RPC_SOCKET_PATH:-/var/run/$(warren_env_product_dir "$WARREN_PRODUCT_ENV")}"

"$W" status | grep -q '^Connected' || {
    echo "precondition: connect the app to $SAME first (it reads $("$W" status | head -1))" >&2
    exit 1
}
if [ "$YES" -eq 0 ]; then
    printf 'The app will be disconnected for the second half (a few minutes), then reconnected. Go on? [y/N] '
    read -r answer
    case "$answer" in y|Y|yes|oui) ;; *) echo "stopped"; exit 1 ;; esac
fi

WORK="$(mktemp -d)"
PASS="$WORK/pass"
(umask 077; openssl rand -hex 24 > "$PASS")
PROXY_PID=""
PORT=47201

stop_proxy() {
    if [ -n "$PROXY_PID" ]; then
        kill "$PROXY_PID" 2>/dev/null
        wait "$PROXY_PID" 2>/dev/null
        PROXY_PID=""
    fi
}
# shellcheck disable=SC2329 # invoked by the trap
restore() {
    stop_proxy
    "$W" status | grep -q '^Connected' || "$W" connect >/dev/null 2>&1
    # The run is over: the watchdog must not reconnect an app the owner
    # disconnects later on purpose.
    kill "$WATCHDOG_PID" 2>/dev/null
}
# Independent watchdog: the app is reconnected even if this script is killed.
nohup bash -c "sleep $(( 600 + RUNS * 300 )); '$W' status | grep -q '^Connected' || '$W' connect" >/dev/null 2>&1 &
WATCHDOG_PID=$!
trap restore EXIT

start_proxy() { # <exit> <mtu or empty> <label>
    local exit_spec="$1" mtu="$2" label="$3"
    env -i PATH=/usr/bin:/bin HOME="$HOME" \
        WARREN_MNEMONIC_FILE="$MNEMONIC" WARREN_PROXY_PASSWORD_FILE="$PASS" \
        WARREN_SOCKS_LISTEN="127.0.0.1:${PORT}" \
        WARREN_HTTP_LISTEN="127.0.0.1:$((PORT + 1))" \
        WARREN_HEALTH_LISTEN="127.0.0.1:$((PORT + 2))" \
        WARREN_EXITS="$exit_spec" WARREN_CIRCUIT=single \
        ${mtu:+WARREN_TUNNEL_INITIAL_MTU="$mtu"} \
        "$PROXY" > "$WORK/proxy-$label.log" 2>&1 &
    PROXY_PID=$!
    local code=""
    for _ in $(seq 1 "${BENCH_UP_TIMEOUT:-120}"); do
        code="$(curl -s -m2 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$((PORT + 2))/healthz")"
        [ "$code" = 200 ] && return 0
        kill -0 "$PROXY_PID" 2>/dev/null || break
        sleep 1
    done
    echo "  the proxy on $exit_spec did not come up (/healthz $code)" >&2
    stop_proxy
    return 1
}

proxy_args() {
    printf '%s\n' -x "http://warren:$(cat "$PASS")@127.0.0.1:$((PORT + 1))"
}

median() { sort -n | awk '{v[NR]=$1} END {if (NR==0) {print "-"; exit} m=(NR%2)?v[(NR+1)/2]:(v[NR/2]+v[NR/2+1])/2; print m}'; }

measure() { # <label> [curl proxy args...]
    local label="$1"; shift
    local where samples kept mbits req
    where="$(curl -s -m15 "$@" https://www.cloudflare.com/cdn-cgi/trace | grep -E '^(loc|colo)=' | tr '\n' ' ')"
    # Only a download that ended without error and brought every byte counts.
    samples="$(for _ in $(seq 1 "$RUNS"); do
        curl -s -m300 "$@" -o /dev/null \
            -w '%{exitcode} %{size_download} %{speed_download}\n' \
            "https://speed.cloudflare.com/__down?bytes=$SIZE"
    done | awk -v size="$SIZE" '$1==0 && $2==size && $3>0 {printf "%.1f\n", $3*8/1000000}')"
    kept="$(printf '%s' "$samples" | grep -c .)"
    mbits="$(printf '%s\n' "$samples" | grep . | median) ($kept/$RUNS)"
    req="$(for _ in 1 2 3 4 5; do
        curl -s -m15 "$@" -o /dev/null -w '%{time_total}\n' https://www.cloudflare.com/cdn-cgi/trace
    done | awk '$1>0 {printf "%.0f\n", $1*1000}' | median)"
    printf '| %-13s | %-22s | %-17s | %10s |\n' "$label" "${where:-unreachable}" "$mbits" "$req"
}

measure_proxy() { # <label> <exit> <mtu or empty>
    if start_proxy "$2" "$3" "$1"; then
        local args=()
        while IFS= read -r a; do args+=("$a"); done < <(proxy_args)
        measure "$1" "${args[@]}"
        stop_proxy
        sleep 3
    else
        printf '| %-13s | %-22s | %-17s | %10s |\n' "$1" "did not come up" "-" "-"
    fi
}

echo "Environment: $WARREN_PRODUCT_ENV; same=$SAME other=$OTHER; $RUNS x $SIZE bytes per path"
echo "Proxy: $("$PROXY" --version 2>/dev/null || basename "$PROXY")"
echo
echo "| path          | egress                 | Mbit/s med (kept) | req ms med |"
echo "|---------------|------------------------|-------------------|------------|"
measure app-tunnel
measure_proxy nested-same "$SAME" "$NESTED_MTU"
measure_proxy nested-other "$OTHER" "$NESTED_MTU"
"$W" disconnect >/dev/null 2>&1
for _ in $(seq 1 20); do "$W" status | grep -q '^Disconnected' && break; sleep 1; done
measure physical
measure_proxy alone-same "$SAME" ""
measure_proxy alone-other "$OTHER" ""
"$W" connect >/dev/null 2>&1
echo
echo "The gain of a local client session is nested-same against alone-same."
echo "Proxy logs: $WORK"
