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

echo "ci/notarize-pkg.sh"
NOTARIZE="$HERE/notarize-pkg.sh"
# shellcheck disable=SC2016 # the literal text the script carries
check "it reads the helper" 1 \
	"$(grep -cxF 'source "$HERE/../scripts/utils/notarytool-auth.sh"' "$NOTARIZE")"
# shellcheck disable=SC2016 # the literal text the script carries
check "its three notarytool calls take the arguments the helper picked" 3 \
	"$(grep -E '(^|\$\()[[:space:]]*xcrun notarytool' "$NOTARIZE" | grep -cF '"${NOTARYTOOL_AUTH[@]}"')"
check "and it makes no other" 3 \
	"$(grep -cE '(^|\$\()[[:space:]]*xcrun notarytool' "$NOTARIZE")"
check "neither it nor build.sh names a notarytool credential of its own" 0 \
	"$(cat "$NOTARIZE" "$ROOT/build.sh" | grep -cE -- '--keychain-profile|--key-id|--issuer')"

echo "the key file of the release job (ci/notary-key.sh)"
NOTARY_KEY="$HERE/notary-key.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir "$TMP/runner"
p8="$(printf -- '-----BEGIN PRIVATE KEY-----\nnot a real key\n-----END PRIVATE KEY-----')"
printf '%s' "$p8" > "$TMP/expected.p8"
b64="$(base64 < "$TMP/expected.p8" | tr -d '\n')"
# write_key <NAME=value...>: runs `write` under the umask a runner step has.
# shellcheck disable=SC2016 # expanded by the inner shell
write_key() {
	: > "$TMP/github_env"
	env -i PATH="$PATH" RUNNER_TEMP="$TMP/runner" GITHUB_ENV="$TMP/github_env" "$@" \
		bash -c 'umask 022; exec bash "$1" write' _ "$NOTARY_KEY" 2>&1
}
mode() { stat -c %a "$1" 2> /dev/null || stat -f %Lp "$1"; }

out="$(write_key APPSTORECONNECT_API_KEY_B64="$b64")"
path="$(sed -n 's/^APPSTORECONNECT_API_KEY_PATH=//p' "$TMP/github_env")"
check "it hands the key's path to the following steps" yes \
	"$([ -n "$path" ] && [ -f "$path" ] && echo yes || echo no)"
check "the file holds the decoded key" yes \
	"$(cmp -s "$TMP/expected.p8" "$path" && echo yes || echo no)"
check "only the runner user can read it" 600 "$(mode "$path")"
check "it prints nothing" "" "$out"
check "without the key it refuses" 1 "$(status write_key)"
check "and hands no path on" 0 "$(grep -c APPSTORECONNECT_API_KEY_PATH "$TMP/github_env")"
env -i PATH="$PATH" APPSTORECONNECT_API_KEY_PATH="$path" bash "$NOTARY_KEY" wipe
check "wipe removes the key and the directory it made" yes \
	"$([ ! -e "$path" ] && [ ! -e "$(dirname "$path")" ] && echo yes || echo no)"
mkdir "$TMP/shared"
: > "$TMP/shared/AuthKey.p8"
: > "$TMP/shared/other"
env -i PATH="$PATH" APPSTORECONNECT_API_KEY_PATH="$TMP/shared/AuthKey.p8" bash "$NOTARY_KEY" wipe
check "wipe never removes anything but the key" yes \
	"$([ -f "$TMP/shared/other" ] && [ ! -e "$TMP/shared/AuthKey.p8" ] && echo yes || echo no)"
check "a verb it does not know is refused" 1 "$(status bash "$NOTARY_KEY" show)"

echo "release.yml"
WORKFLOW="$ROOT/.github/workflows/release.yml"
job="$(awk '/^  build-macos:$/ { on = 1; print; next } on && /^  [a-z][a-z0-9-]*:$/ { exit } on' "$WORKFLOW")"
count() { printf '%s\n' "$job" | grep -cE "$1"; }
gate="$(awk '/name: Refuse a tag without every signing identity of its channel/ { on = 1 } on { print } on && /run: bash ci\/require-signing-identities\.sh/ { exit }' "$WORKFLOW")"
for secret in APPSTORECONNECT_API_KEY_BASE64 APPSTORECONNECT_API_KEY_ID APPSTORECONNECT_API_ISSUER_ID; do
	check "the signing gate reads $secret" 1 \
		"$(printf '%s\n' "$gate" | grep -cE "^          $secret: \\\$\{\{ secrets\.$secret \}\}$")"
done
check "build-macos takes the key under the name the iOS job uses" 1 \
	"$(count '^      APPSTORECONNECT_API_KEY_B64: \$\{\{ secrets\.APPSTORECONNECT_API_KEY_BASE64 \}\}$')"
for secret in APPSTORECONNECT_API_KEY_ID APPSTORECONNECT_API_ISSUER_ID; do
	check "build-macos takes $secret" 1 \
		"$(count "^      $secret: \\\$\{\{ secrets\.$secret \}\}$")"
done
check "build-macos writes the key file when it has the key" 1 \
	"$(printf '%s\n' "$job" | grep -A2 'name: Write the App Store Connect API key' \
		| grep -cF "if: env.APPSTORECONNECT_API_KEY_B64 != ''")"
first_line() { printf '%s\n' "$job" | grep -nF "$1" | head -1 | cut -d: -f1; }
check "before the first build" yes \
	"$([ "$(first_line 'bash ci/notary-key.sh write')" -lt "$(first_line 'ci/build-with-retry.sh')" ] && echo yes || echo no)"
check "and wipes it whatever the outcome" 1 \
	"$(printf '%s\n' "$job" | grep -A2 'name: Wipe the App Store Connect API key from runner' \
		| grep -cF "if: always() && env.APPSTORECONNECT_API_KEY_PATH != ''")"
check "the hosted runner refusal applies only without a complete key" 1 \
	"$(printf '%s\n' "$job" | grep -A1 'name: Refuse a signed macOS build on a hosted runner' \
		| grep -cF "&& (env.APPSTORECONNECT_API_KEY_B64 == '' || env.APPSTORECONNECT_API_KEY_ID == '' || env.APPSTORECONNECT_API_ISSUER_ID == '')")"

echo
echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
