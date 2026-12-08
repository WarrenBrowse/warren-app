#!/usr/bin/env bash

# This script updates ./test-version-response.json by signing ./unsigned-response.json, and
# ./test-version-response-hybrid.json by signing ./unsigned-response-hybrid.json with the test
# legacy key and the test composite key. The JSON data is used by several unit tests, and the
# hybrid file by ci/test-previous-release-accepts-hybrid-metadata.sh. Both test keys are public:
# no channel may trust either (src/defaults.rs, no_channel_trusts_the_published_test_key).

set -eu

SCRIPT_DIR="$( cd "$( dirname "${BASH_SOURCE[0]}" )" && pwd )"
cd "$SCRIPT_DIR"

secret="a459c1ee4f128780592b61454786cb289b38034a3ac1c7860e6e62187ac6e9a9"
pubkey="BB4EF63FFDCC6BD5A19C30CD23B9DE03099407A04463418F17AE338B98AA09D4"
composite_seed="$(cat ./test-composite-seed)"

echo "secret: $secret"
echo "pubkey: $pubkey"

signer() {
    cargo r --bin mullvad-version-metadata --features sign --features client -- "$@"
}

echo -n "$pubkey" > test-pubkey

# The test trust file: the legacy test key and the composite key of the test seed.
composite_line="$(WARREN_UPDATE_SIGNING_SEED="$composite_seed" signer public-key)"
{
    echo "# Test keys only: both private halves are published (update-testdata.sh)."
    echo "ed25519_legacy $(echo "$pubkey" | tr 'A-F' 'a-f')"
    echo "$composite_line"
} > test-trust

# The original unsigned input of test-version-response.json is not kept; the file is re-signed
# only when one is supplied.
if [ -f ./unsigned-response.json ]; then
    WARREN_UPDATE_SIGNING_KEY="$secret" signer sign --file ./unsigned-response.json \
        --trust-file <(grep -v '^mldsa' test-trust) > test-version-response.json
fi

WARREN_UPDATE_SIGNING_KEY="$secret" WARREN_UPDATE_SIGNING_SEED="$composite_seed" \
    signer sign --file ./unsigned-response-hybrid.json --trust-file ./test-trust \
    > test-version-response-hybrid.json
