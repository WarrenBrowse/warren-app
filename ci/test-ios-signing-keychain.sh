#!/usr/bin/env bash
# The signed iOS archive reaches codesign minutes after the keychain holding
# the distribution key was unlocked. A keychain made by `security
# create-keychain` locks itself after 300 s, and codesign then waits forever
# for a password no one types: release dry run 49719437616 sat two hours on an
# orphan codesign until the job timeout. This builds a keychain the way
# release.yml does and asks macOS for its lock settings.
#
#   bash ci/test-ios-signing-keychain.sh    (macOS)
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
WORKFLOW="$ROOT/.github/workflows/release.yml"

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

echo "release.yml build-ios"
check "it creates the signing keychain through ci/ios-signing-keychain.sh" 1 \
	"$(grep -cxF '          . ci/ios-signing-keychain.sh && ios_signing_keychain_create warren-ios.keychain' "$WORKFLOW")"
check "it creates no keychain any other way" 0 \
	"$(grep -c 'security create-keychain' "$WORKFLOW")"
created="$(grep -n 'ios_signing_keychain_create warren-ios.keychain' "$WORKFLOW" | head -1 | cut -d: -f1)"
# shellcheck disable=SC2016 # the workflow's own text, not an expansion
imported="$(grep -n 'security import "$tmp_cert" -k warren-ios.keychain' "$WORKFLOW" | head -1 | cut -d: -f1)"
check "it creates the keychain before importing the certificate" yes \
	"$([ -n "$created" ] && [ -n "$imported" ] && [ "$created" -lt "$imported" ] && echo yes || echo no)"

echo "ios_signing_keychain_create"
TMP="$(mktemp -d)"
keychain="$TMP/probe.keychain"
trap 'security delete-keychain "$keychain" 2> /dev/null; rm -rf "$TMP"' EXIT
# shellcheck source=ci/ios-signing-keychain.sh
. "$HERE/ios-signing-keychain.sh"
ios_signing_keychain_create "$keychain" > /dev/null 2>&1
info="$(security show-keychain-info "$keychain" 2>&1)"
check "the keychain exists" yes \
	"$({ [ -e "$keychain-db" ] || [ -e "$keychain" ]; } && echo yes || echo no)"
check "the keychain never locks on a timeout" yes \
	"$(printf '%s' "$info" | grep -q 'no-timeout' && echo yes || echo "no ($info)")"
check "the keychain does not lock on sleep" no \
	"$(printf '%s' "$info" | grep -q 'lock-on-sleep' && echo yes || echo no)"

echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
