# shellcheck shell=bash
#
# How `xcrun notarytool` authenticates to Apple's notary service. Source it,
# call notarytool_auth, and pass "${NOTARYTOOL_AUTH[@]}" to notarytool.
#
# The App Store Connect API key comes first: it is a file the release job
# writes, so any macOS runner can notarize with it. A notarytool keychain
# profile only exists on a machine where someone ran `store-credentials` in
# the runner user's own session, which SSH cannot do on the self-hosted Mac.
#
#   APPSTORECONNECT_API_KEY_PATH   the .p8 private key file
#   APPSTORECONNECT_API_KEY_ID     its key id
#   APPSTORECONNECT_API_ISSUER_ID  the issuer id of the team key
#
# or, as a fallback, NOTARIZE_KEYCHAIN and NOTARIZE_KEYCHAIN_PROFILE (or
# their WARREN_NOTARIZE_* equivalents, which CI sets from its secrets).
#
# Nothing here prints a credential, nor the path of the key.

# Read by the sourcing script, not here.
# shellcheck disable=SC2034
NOTARYTOOL_AUTH=()
# shellcheck disable=SC2034
NOTARYTOOL_AUTH_METHOD=""

notarytool_auth() {
    NOTARYTOOL_AUTH=()
    NOTARYTOOL_AUTH_METHOD=""
    if [[ -n ${APPSTORECONNECT_API_KEY_PATH:-} && -n ${APPSTORECONNECT_API_KEY_ID:-} \
        && -n ${APPSTORECONNECT_API_ISSUER_ID:-} ]]; then
        NOTARYTOOL_AUTH=(
            --key "$APPSTORECONNECT_API_KEY_PATH"
            --key-id "$APPSTORECONNECT_API_KEY_ID"
            --issuer "$APPSTORECONNECT_API_ISSUER_ID"
        )
        NOTARYTOOL_AUTH_METHOD="api-key"
        return 0
    fi

    local keychain="${NOTARIZE_KEYCHAIN:-${WARREN_NOTARIZE_KEYCHAIN:-}}"
    local profile="${NOTARIZE_KEYCHAIN_PROFILE:-${WARREN_NOTARIZE_KEYCHAIN_PROFILE:-}}"
    if [[ -n $keychain && -n $profile ]]; then
        NOTARYTOOL_AUTH=(--keychain "$keychain" --keychain-profile "$profile")
        NOTARYTOOL_AUTH_METHOD="keychain-profile"
        return 0
    fi

    {
        echo "notarytool has no complete credential. Set either the App Store Connect API key"
        echo "(APPSTORECONNECT_API_KEY_PATH, APPSTORECONNECT_API_KEY_ID, APPSTORECONNECT_API_ISSUER_ID)"
        echo "or a keychain profile (NOTARIZE_KEYCHAIN and NOTARIZE_KEYCHAIN_PROFILE, or their"
        echo "WARREN_NOTARIZE_* equivalents)."
    } >&2
    return 1
}
