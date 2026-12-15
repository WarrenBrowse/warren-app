#!/usr/bin/env bash
# How the macOS pkg authenticates to Apple's notary service. The App Store
# Connect API key is a file the job writes, so a runner that cannot hold a
# notarytool keychain profile (a GitHub-hosted one, or the self-hosted Mac,
# whose runner keychain cannot be written over SSH) still notarizes. The
# keychain profile stays a fallback.
#
#   bash ci/test-macos-notarization.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
HELPER="$ROOT/scripts/utils/notarytool-auth.sh"

failures=0
checks=0
check() { # check <description> <expected> <actual>
	checks=$((checks + 1))
	if [ "$2" = "$3" ]; then
		printf '  ok   %s\n' "$1"
	else
		printf '  FAIL %s (expected %s, got %s)\n' "$1" "$2" "$3"
		failures=$((failures + 1))
	fi
}

# auth <NAME=value...>: the method and the notarytool arguments the helper
# picks from exactly that environment, on one line. A developer's own
# NOTARIZE_* or APPSTORECONNECT_* variables never reach it.
# shellcheck disable=SC2016 # expanded by the inner shell
auth() {
	env -i PATH="$PATH" "$@" bash -c '
		source "$1" || exit 2
		notarytool_auth 2> /dev/null || exit $?
		echo "$NOTARYTOOL_AUTH_METHOD ${NOTARYTOOL_AUTH[*]}"
	' _ "$HELPER"
}
# What the helper itself prints, on both streams.
# shellcheck disable=SC2016 # expanded by the inner shell
auth_output() {
	env -i PATH="$PATH" "$@" bash -c 'source "$1" || exit 2; notarytool_auth' _ "$HELPER" 2>&1
}
status() { "$@" > /dev/null 2>&1; echo $?; }

key=(APPSTORECONNECT_API_KEY_PATH=/run/key/AuthKey.p8
	APPSTORECONNECT_API_KEY_ID=KEYID12345
	APPSTORECONNECT_API_ISSUER_ID=issuer-uuid)
keychain=(NOTARIZE_KEYCHAIN=/k/login.keychain-db NOTARIZE_KEYCHAIN_PROFILE=warren-notary)
with_key="api-key --key /run/key/AuthKey.p8 --key-id KEYID12345 --issuer issuer-uuid"
with_profile="keychain-profile --keychain /k/login.keychain-db --keychain-profile warren-notary"

echo "notarytool authentication"
check "the App Store Connect API key authenticates when its three inputs are set" \
	"$with_key" "$(auth "${key[@]}")"
check "the API key wins over a keychain profile" \
	"$with_key" "$(auth "${key[@]}" "${keychain[@]}")"
check "the keychain profile authenticates without the API key" \
	"$with_profile" "$(auth "${keychain[@]}")"
check "the WARREN_* keychain names stand in for the upstream ones" \
	"$with_profile" \
	"$(auth WARREN_NOTARIZE_KEYCHAIN=/k/login.keychain-db WARREN_NOTARIZE_KEYCHAIN_PROFILE=warren-notary)"
for missing in APPSTORECONNECT_API_KEY_PATH APPSTORECONNECT_API_KEY_ID APPSTORECONNECT_API_ISSUER_ID; do
	check "an API key without $missing falls back to the keychain profile" \
		"$with_profile" "$(auth "${key[@]}" "$missing=" "${keychain[@]}")"
done
check "with neither complete, it refuses" 1 \
	"$(status auth APPSTORECONNECT_API_KEY_ID=KEYID12345 NOTARIZE_KEYCHAIN_PROFILE=warren-notary)"
out="$(auth_output APPSTORECONNECT_API_KEY_PATH=/run/key/AuthKey.p8 APPSTORECONNECT_API_KEY_ID=KEYID12345)"
check "and the refusal names both ways to authenticate" yes \
	"$(case "$out" in *APPSTORECONNECT_API_ISSUER_ID*NOTARIZE_KEYCHAIN_PROFILE*) echo yes ;; *) echo no ;; esac)"
check "and carries no credential value" no \
	"$(case "$out" in *KEYID12345* | */run/key/*) echo yes ;; *) echo no ;; esac)"
check "it prints nothing when it authenticates" "" "$(auth_output "${key[@]}")"

echo "build.sh"
check "build.sh reads the helper" 1 \
	"$(grep -cE '^[[:space:]]*source scripts/utils/notarytool-auth\.sh$' "$ROOT/build.sh")"
# shellcheck disable=SC2016 # the literal text build.sh carries
check "build.sh submits the pkg with the arguments the helper picked" 1 \
	"$(grep -A1 'xcrun notarytool submit' "$ROOT/build.sh" | grep -cF '"${NOTARYTOOL_AUTH[@]}"')"
check "build.sh names no notarytool credential of its own" 0 \
	"$(grep -cE -- '--keychain-profile|--key-id|--issuer' "$ROOT/build.sh")"

echo
echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
