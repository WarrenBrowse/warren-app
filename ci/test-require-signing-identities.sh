#!/usr/bin/env bash
# Tests for ci/require-signing-identities.sh: a production tag is refused
# while any signing identity is missing; a beta tag is held only to the update
# signer's seed its trust file pins; either channel needs its seed exactly
# when its trust file pins a composite key.
#
#   bash ci/test-require-signing-identities.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$HERE/require-signing-identities.sh"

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

all_set() {
	WARREN_CSC_LINK_MACOS=x WARREN_CSC_KEY_PASSWORD_MACOS=x \
		WARREN_CSC_INSTALLER_LINK_MACOS=x WARREN_CSC_INSTALLER_KEY_PASSWORD_MACOS=x \
		WARREN_NOTARIZE_KEYCHAIN=x WARREN_NOTARIZE_KEYCHAIN_PROFILE=x \
		SIMPLYSIGN_USER=x SIMPLYSIGN_TOTP_SECRET=x SIMPLYSIGN_CERT_SHA1=x \
		ANDROID_KEYSTORE_BASE64=x ANDROID_KEYSTORE_PASSWORD=x \
		ANDROID_KEY_ALIAS=x ANDROID_KEY_PASSWORD=x \
		GOOGLE_PLAY_SERVICE_ACCOUNT_JSON=x WARREN_UPDATE_SIGNING_KEY=x \
		WARREN_UPDATE_SIGNING_SEED_BETA=x WARREN_UPDATE_SIGNING_SEED_PROD=x "$@"
}
status() { "$@" > /dev/null 2>&1; echo $?; }

check "a beta tag needs no platform identity" 0 \
	"$(status env -u WARREN_CSC_LINK_MACOS WARREN_UPDATE_SIGNING_SEED_BETA=x bash "$SCRIPT" beta)"
# The beta trust file pins the beta update signer's composite key, and its
# metadata signing step refuses to sign without the seed.
check "a beta tag without the beta update signer's seed is refused" 1 \
	"$(status env -u WARREN_UPDATE_SIGNING_SEED_BETA bash "$SCRIPT" beta)"
out=$(env -u WARREN_UPDATE_SIGNING_SEED_BETA bash "$SCRIPT" beta 2>&1)
check "and the refusal names the seed" yes \
	"$(case "$out" in *WARREN_UPDATE_SIGNING_SEED_BETA*) echo yes ;; *) echo no ;; esac)"
check "a production tag with every identity passes" 0 \
	"$(status all_set bash "$SCRIPT" prod)"
# The pkg is signed with the Developer ID Installer identity, a certificate of
# its own. A signed but unnotarized pkg is still refused by Gatekeeper, and
# all_set gives build.sh the keychain and its profile as its only notarization
# credential, so either one missing leaves it none. The Windows
# installer is signed with the Certum certificate held in SimplySign, which
# ci/codemagic/simplysign-login.ps1 opens with the account and its TOTP seed and
# build.sh selects by thumbprint. The keystore is useless without its
# password, alias and key password, and the prod app reaches Android users
# through the Play upload only.
for missing in WARREN_CSC_LINK_MACOS WARREN_CSC_KEY_PASSWORD_MACOS \
	WARREN_CSC_INSTALLER_LINK_MACOS WARREN_CSC_INSTALLER_KEY_PASSWORD_MACOS \
	WARREN_NOTARIZE_KEYCHAIN WARREN_NOTARIZE_KEYCHAIN_PROFILE \
	SIMPLYSIGN_USER SIMPLYSIGN_TOTP_SECRET SIMPLYSIGN_CERT_SHA1 \
	ANDROID_KEYSTORE_BASE64 ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS \
	ANDROID_KEY_PASSWORD GOOGLE_PLAY_SERVICE_ACCOUNT_JSON \
	WARREN_UPDATE_SIGNING_KEY; do
	check "a production tag without $missing is refused" 1 \
		"$(status all_set env "$missing=" bash "$SCRIPT" prod)"
done
# build.sh notarizes with the App Store Connect API key when the job has it,
# and with the keychain profile otherwise: either one is enough.
asc=(APPSTORECONNECT_API_KEY_BASE64=x APPSTORECONNECT_API_KEY_ID=x APPSTORECONNECT_API_ISSUER_ID=x)
check "a production tag notarizing with the App Store Connect API key passes without the keychain profile" 0 \
	"$(status all_set env WARREN_NOTARIZE_KEYCHAIN= WARREN_NOTARIZE_KEYCHAIN_PROFILE= "${asc[@]}" bash "$SCRIPT" prod)"
for missing in APPSTORECONNECT_API_KEY_BASE64 APPSTORECONNECT_API_KEY_ID APPSTORECONNECT_API_ISSUER_ID; do
	check "a production tag without the keychain profile nor $missing is refused" 1 \
		"$(status all_set env WARREN_NOTARIZE_KEYCHAIN= WARREN_NOTARIZE_KEYCHAIN_PROFILE= "${asc[@]}" "$missing=" bash "$SCRIPT" prod)"
done
out=$(all_set env WARREN_NOTARIZE_KEYCHAIN_PROFILE= APPSTORECONNECT_API_KEY_ID= bash "$SCRIPT" prod 2>&1)
check "and the refusal names both ways to notarize" yes \
	"$(case "$out" in *APPSTORECONNECT_API_KEY_BASE64*WARREN_NOTARIZE_KEYCHAIN_PROFILE*) echo yes ;; *) echo no ;; esac)"
out=$(env -u WARREN_CSC_LINK_MACOS bash "$SCRIPT" prod 2>&1)
check "the refusal names what is missing" yes \
	"$(case "$out" in *WARREN_CSC_LINK_MACOS*) echo yes ;; *) echo no ;; esac)"
check "an unknown channel is refused" 1 "$(status all_set bash "$SCRIPT" staging)"

# The second argument is the run's publish decision. A build-only run of the
# production channel is how its path is proven before any identity exists, so
# it reports what is missing and goes on; a publishing run stays refused.
check "a production run that publishes is refused without its identities" 1 \
	"$(status env -u WARREN_CSC_LINK_MACOS bash "$SCRIPT" prod true)"
check "an empty publish decision publishes" 1 \
	"$(status env -u WARREN_CSC_LINK_MACOS bash "$SCRIPT" prod "")"
check "a build-only production run goes on without its identities" 0 \
	"$(status env -u WARREN_CSC_LINK_MACOS -u WARREN_UPDATE_SIGNING_SEED_BETA bash "$SCRIPT" prod false)"
out=$(env -u WARREN_CSC_LINK_MACOS bash "$SCRIPT" prod false 2>&1)
check "and warns with every missing name" yes \
	"$(case "$out" in *::warning::*WARREN_CSC_LINK_MACOS*) echo yes ;; *) echo no ;; esac)"
check "a build-only beta run goes on without the beta seed" 0 \
	"$(status env -u WARREN_UPDATE_SIGNING_SEED_BETA bash "$SCRIPT" beta false)"
check "a publish decision it does not know is refused" 1 \
	"$(status all_set bash "$SCRIPT" prod maybe)"

# The production trust file pins the production update signer's composite
# key, so its metadata signing step refuses to sign without the seed.
check "a production tag without its seed is refused" 1 \
	"$(status all_set env -u WARREN_UPDATE_SIGNING_SEED_PROD bash "$SCRIPT" prod)"
out=$(all_set env -u WARREN_UPDATE_SIGNING_SEED_PROD bash "$SCRIPT" prod 2>&1)
check "and the refusal names the production seed" yes \
	"$(case "$out" in *WARREN_UPDATE_SIGNING_SEED_PROD*) echo yes ;; *) echo no ;; esac)"
# The seed is required only where the trust file pins a key line other than the
# legacy one: a copy of the script beside a legacy-only trust file shows it.
TMP="$(mktemp -d)"
trap 'find "$TMP" -delete' EXIT
mkdir -p "$TMP/ci" "$TMP/mullvad-update"
cp "$SCRIPT" "$TMP/ci/require-signing-identities.sh"
cp "$HERE/../mullvad-update/warren-trusted-metadata-signing-pubkeys-beta" "$TMP/mullvad-update/"
grep -v '^mldsa' "$HERE/../mullvad-update/warren-trusted-metadata-signing-pubkeys" \
	> "$TMP/mullvad-update/warren-trusted-metadata-signing-pubkeys"
check "a production tag without its seed passes while its trust file pins no composite key" 0 \
	"$(status all_set env -u WARREN_UPDATE_SIGNING_SEED_PROD bash "$TMP/ci/require-signing-identities.sh" prod)"
find "$TMP/mullvad-update/warren-trusted-metadata-signing-pubkeys-beta" -delete
check "a trust file missing from the checkout is refused" 1 \
	"$(status all_set bash "$TMP/ci/require-signing-identities.sh" beta)"

echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
