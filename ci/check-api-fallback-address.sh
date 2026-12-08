#!/usr/bin/env bash
# Checks that the API address each build bundles (warren-product-env,
# api_fallback_ipv4, mirrored in scripts/utils/product-env.sh) is still what
# public DNS answers for that environment's API host.
#
# A daemon uses the bundled address only on a start where no name resolves and
# nothing is stored, and replaces it with the DNS answer as soon as a name
# resolves. So a stale bundled address costs nothing on a working network and
# walls exactly the machines it exists for: the API moved, the build still
# names the old machine. The release refuses to build on a stale one, and the
# daily watch reports the drift the day DNS changes.
#
# Usage: check-api-fallback-address.sh [prod|beta|staging ...]
#   (no argument: every environment)
# Exit: 0 every bundled address matches, 1 at least one is stale,
#       2 an environment could not be checked (no resolver answered).
# WARREN_DIG overrides the dig binary (tests).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=SCRIPTDIR/../scripts/utils/product-env.sh
source "$here/../scripts/utils/product-env.sh"

dig_bin="${WARREN_DIG:-dig}"
# Two operators, so one resolver's outage or stale cache is not read as a
# verdict about the API.
resolvers=(1.1.1.1 8.8.8.8)

if [[ $# -eq 0 ]]; then
    set -- prod beta staging
fi

stale=0
unchecked=0
for env in "$@"; do
    if ! warren_env_is_valid "$env"; then
        printf 'error: environment must be prod, beta or staging, got: %s\n' "$env" >&2
        exit 2
    fi
    host="$(warren_env_api_host "$env")"
    bundled="$(warren_env_api_fallback_ipv4 "$env")"
    answered=0
    for resolver in "${resolvers[@]}"; do
        # +short follows a CNAME and prints its target too; keep the A records.
        if ! output="$("$dig_bin" +short +time=3 +tries=2 A "$host" "@$resolver" 2>/dev/null)"; then
            printf '%s: resolver %s did not answer\n' "$env" "$resolver" >&2
            continue
        fi
        addresses="$(printf '%s\n' "$output" | grep -E '^[0-9]+(\.[0-9]+){3}$' || true)"
        if [[ -z "$addresses" ]]; then
            printf '%s: resolver %s returned no A record for %s\n' "$env" "$resolver" "$host" >&2
            continue
        fi
        answered=1
        if ! printf '%s\n' "$addresses" | grep -qxF "$bundled"; then
            printf '%s: %s answers %s from %s, the build bundles %s\n' \
                "$env" "$host" "$(printf '%s' "$addresses" | tr '\n' ' ')" "$resolver" "$bundled"
            stale=1
            continue 2
        fi
    done
    if [[ $answered -eq 0 ]]; then
        printf '%s: no resolver answered for %s; cannot check\n' "$env" "$host" >&2
        unchecked=1
        continue
    fi
    printf '%s: %s still answers %s\n' "$env" "$host" "$bundled"
done

if [[ $stale -ne 0 ]]; then
    printf '\nUpdate api_fallback_ipv4 in warren-product-env/src/lib.rs and its mirror in\nscripts/utils/product-env.sh to what DNS answers now.\n' >&2
    exit 1
fi
if [[ $unchecked -ne 0 ]]; then
    exit 2
fi
