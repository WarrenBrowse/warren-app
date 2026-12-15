#!/usr/bin/env bash
# Refuses a release while any of its signing identities is missing.
# A production build must never ship unsigned, or signed with the debug key the
# beta channel uses; beta stays buildable without the platform identities.
# Either channel needs its update signer's seed once its trust file pins a
# composite key: the metadata signing step refuses to sign without it, and
# that step runs after every build, so the tag is refused here instead.
#
#   bash ci/require-signing-identities.sh <prod|beta> [publish]
# The identities are read from the environment, under their secret names.
# `publish` is the run's decision (empty means true). A build-only run
# (`false`) only warns: it is how the production path is built before its
# identities exist, and it publishes nothing that would need them.
set -euo pipefail

channel="${1:-}"
case "$channel" in
    beta | prod) ;;
    *)
        echo "::error::unknown release channel '$channel'" >&2
        exit 1
        ;;
esac
publish="${2:-}"
case "$publish" in
    '' | true) publish=true ;;
    false) ;;
    *)
        echo "::error::publish must be true or false, got '$publish'" >&2
        exit 1
        ;;
esac

trust_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/mullvad-update"
case "$channel" in
    beta)
        trust="$trust_dir/warren-trusted-metadata-signing-pubkeys-beta"
        seed_name=WARREN_UPDATE_SIGNING_SEED_BETA
        ;;
    prod)
        trust="$trust_dir/warren-trusted-metadata-signing-pubkeys"
        seed_name=WARREN_UPDATE_SIGNING_SEED_PROD
        ;;
esac
if [ ! -f "$trust" ]; then
    echo "::error::the $channel trust file is missing: $trust" >&2
    exit 1
fi

missing=()
# A key line whose suite is not the legacy one pins a composite key.
if awk '!/^#/ && NF > 0 && $1 != "ed25519_legacy" { found = 1 } END { exit !found }' "$trust"; then
    if [ -z "${!seed_name:-}" ]; then
        missing+=("$seed_name")
    fi
fi

# macOS: the Developer ID Application certificate for the app, the Developer
# ID Installer certificate for the pkg, and a notarization credential
# (Gatekeeper refuses a signed pkg that is not notarized): the App Store
# Connect API key, or the notarytool keychain and profile, since build.sh
# authenticates with whichever is complete. Windows: the Certum SimplySign
# account and its TOTP seed, which open the cloud certificate on the runner
# (ci/codemagic/simplysign-login.ps1), and that certificate's thumbprint, by
# which build.sh signs. Android: the upload keystore with its passwords and
# alias, and the Play service account, since the prod app reaches Android
# users through the store only.
if [ "$channel" = prod ]; then
    for name in WARREN_CSC_LINK_MACOS WARREN_CSC_KEY_PASSWORD_MACOS \
        WARREN_CSC_INSTALLER_LINK_MACOS WARREN_CSC_INSTALLER_KEY_PASSWORD_MACOS \
        SIMPLYSIGN_USER SIMPLYSIGN_TOTP_SECRET SIMPLYSIGN_CERT_SHA1 \
        ANDROID_KEYSTORE_BASE64 ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS \
        ANDROID_KEY_PASSWORD GOOGLE_PLAY_SERVICE_ACCOUNT_JSON \
        WARREN_UPDATE_SIGNING_KEY; do
        if [ -z "${!name:-}" ]; then
            missing+=("$name")
        fi
    done

    notary_key=()
    for name in APPSTORECONNECT_API_KEY_BASE64 APPSTORECONNECT_API_KEY_ID \
        APPSTORECONNECT_API_ISSUER_ID; do
        if [ -z "${!name:-}" ]; then
            notary_key+=("$name")
        fi
    done
    if [ "${#notary_key[@]}" -gt 0 ] &&
        { [ -z "${WARREN_NOTARIZE_KEYCHAIN:-}" ] || [ -z "${WARREN_NOTARIZE_KEYCHAIN_PROFILE:-}" ]; }; then
        missing+=("${notary_key[*]} (or WARREN_NOTARIZE_KEYCHAIN and WARREN_NOTARIZE_KEYCHAIN_PROFILE)")
    fi
fi

if [ "${#missing[@]}" -gt 0 ]; then
    if [ "$publish" = false ]; then
        echo "::warning::a $channel release would be refused; missing: ${missing[*]}" >&2
        exit 0
    fi
    echo "::error::a $channel release needs every signing identity; missing: ${missing[*]}" >&2
    exit 1
fi
echo "every $channel signing identity is present"
