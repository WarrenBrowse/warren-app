#!/usr/bin/env bash
#
# Fetch the live signed Warren exit list from <api-url>/v1/exits, verify its
# Ed25519 signature against the server keys of that API's environment with
# warren-discovery-core's warren_relays_verify (the authoritative
# canonicalization), and write it to dist-assets/warren-relays.json so the
# packaged client ships with an up-to-date bootstrap cache.
#
#   ci/fetch-warren-relays.sh <api-url> [expected-pubkey-hex[,another]]
#
# A fetch failure (API down, offline runner) is a warning: the client ships
# without a baked list and fetches on first launch. A fetched list whose
# signature does NOT verify fails the build: an unverifiable bootstrap is
# never baked. An environment with no provisioned server key bakes nothing,
# since the client it builds refuses every list. Needs the ../warren-contract
# sibling checkout.
#
# There is no default API host on purpose: a default once baked the production
# network's exit list into whatever was being built, which stays invisible
# while both hosts answer and becomes a wrong-network app when they diverge.
set -uo pipefail

API="${1:-}"
OUT="dist-assets/warren-relays.json"
LOG="$(mktemp)"
trap 'rm -f "$LOG"' EXIT

if [ -z "$API" ]; then
    echo "::error title=Warren bootstrap::no API host given; pass the channel's API host"
    exit 1
fi

# Each environment's server keys, comma-separated: the contract's table
# (warren_contract::product::Environment), held to it by
# warren-product-env/tests/platform_lockstep.rs.
case "${API%/}" in
    https://api.warrenbrowse.com) ENV_KEYS="f8712a9b80a663ba2a1f2fe37520346930745e4c4bcb69151d577f652e3cfc78" ;;
    https://api.beta.warrenbrowse.com) ENV_KEYS="4c2c9253c426ae4db4cc88703f9ac802a020420c7fea6479c87af530ada72c3e" ;;
    https://api.staging.warrenbrowse.com) ENV_KEYS="c3faea010eb8f24476238314b3f2c6f1b4951bb9fafb117b59ab1f9e6598accb" ;;
    *)
        if [ -z "${2:-}" ]; then
            echo "::error title=Warren bootstrap::$API is no known environment; pass its server key"
            exit 1
        fi
        ENV_KEYS=""
        ;;
esac
KEYS="${2:-$ENV_KEYS}"
if [ -z "$KEYS" ]; then
    echo "::warning title=Warren bootstrap::$API has no provisioned server key; shipping WITHOUT a baked exit list"
    exit 0
fi

URL="$API/v1/exits"
echo "Fetching signed Warren exit list: $URL"
if ! curl -fsS --max-time 30 "$URL" -o "$OUT"; then
    echo "::warning title=Warren bootstrap::could not fetch $URL; shipping WITHOUT a baked exit list (clients fetch on first launch)"
    rm -f "$OUT"
    exit 0
fi

# 0 verified, 1 refused, 2 the verifier kept crashing under Rosetta.
verify_with() {
    for attempt in 1 2 3; do
        cargo run --quiet \
            --manifest-path ../warren-contract/warren-discovery/Cargo.toml \
            -p warren-discovery-core --bin warren_relays_verify -- \
            "$OUT" --expected-pubkey "$1" 2>&1 | tee "$LOG"
        [ "${PIPESTATUS[0]}" -eq 0 ] && return 0
        if grep -qE "SIGSEGV|signal: 11|signal: 4|signal: 6|Illegal instruction|internal compiler error: Segmentation" "$LOG"; then
            echo "::warning title=Warren bootstrap::verifier build crashed under Rosetta (attempt $attempt/3); retrying"
            continue
        fi
        return 1
    done
    return 2
}

echo "Verifying signature against the environment's server keys (build-time gate)"
IFS=',' read -r -a PINS <<< "$KEYS"
for pin in "${PINS[@]}"; do
    verify_with "$pin"
    case $? in
        0)
            echo "Baked verified warren-relays.json ($(wc -c < "$OUT" | tr -d ' ') bytes)"
            exit 0
            ;;
        2)
            echo "::error title=Warren bootstrap::verifier kept crashing under Rosetta; cannot validate the bootstrap list"
            rm -f "$OUT"
            exit 1
            ;;
    esac
done
echo "::error title=Warren bootstrap::fetched exit list FAILED signature verification; refusing to bake into the release"
rm -f "$OUT"
exit 1
