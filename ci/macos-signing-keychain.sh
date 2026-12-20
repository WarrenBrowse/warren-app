#!/usr/bin/env bash
# A throwaway keychain holding the two Developer ID identities that
# ci/sign-macos-assets.py signs with.
#
#   bash ci/macos-signing-keychain.sh create   imports WARREN_CSC_LINK_MACOS_B64 and
#                                              WARREN_CSC_INSTALLER_LINK_MACOS_B64 (base64
#                                              of the .p12 files) with their passwords, and
#                                              hands the keychain to the next steps as
#                                              WARREN_SIGN_KEYCHAIN
#   bash ci/macos-signing-keychain.sh delete   deletes it, which also takes it off the
#                                              search list
#
# The keychain goes on the user search list so codesign and productsign find
# the Developer ID intermediate the .p12 carries when they build the chain.
# Neither certificate file outlives the import, and nothing secret reaches the
# log.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

case "${1:-}" in
create)
	for name in WARREN_CSC_LINK_MACOS_B64 WARREN_CSC_KEY_PASSWORD_MACOS \
		WARREN_CSC_INSTALLER_LINK_MACOS_B64 WARREN_CSC_INSTALLER_KEY_PASSWORD_MACOS; do
		if [ -z "${!name:-}" ]; then
			echo "::error::$name is not set" >&2
			exit 1
		fi
	done
	if [ -z "${GITHUB_ENV:-}" ]; then
		echo "::error::GITHUB_ENV is not set: run this as a workflow step" >&2
		exit 1
	fi
	umask 077
	dir="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/warren-signing-XXXXXX")"
	keychain="$dir/signing.keychain-db"
	# shellcheck source=ci/ios-signing-keychain.sh
	. "$HERE/ios-signing-keychain.sh"
	ios_signing_keychain_create "$keychain"
	security unlock-keychain -p "" "$keychain"
	trap 'rm -f "$dir/application.p12" "$dir/installer.p12"' EXIT
	printf '%s' "$WARREN_CSC_LINK_MACOS_B64" | base64 -d > "$dir/application.p12"
	printf '%s' "$WARREN_CSC_INSTALLER_LINK_MACOS_B64" | base64 -d > "$dir/installer.p12"
	security import "$dir/application.p12" -k "$keychain" -f pkcs12 \
		-P "$WARREN_CSC_KEY_PASSWORD_MACOS" -T /usr/bin/codesign > /dev/null
	security import "$dir/installer.p12" -k "$keychain" -f pkcs12 \
		-P "$WARREN_CSC_INSTALLER_KEY_PASSWORD_MACOS" -T /usr/bin/productsign > /dev/null
	rm -f "$dir/application.p12" "$dir/installer.p12"
	security set-key-partition-list -S apple-tool:,apple: -s -k "" "$keychain" > /dev/null
	searched=()
	while IFS= read -r line; do
		line="${line#"${line%%[![:space:]]*}"}"
		line="${line#\"}"
		searched+=("${line%\"}")
	done < <(security list-keychains -d user)
	security list-keychains -d user -s "$keychain" "${searched[@]}"
	echo "WARREN_SIGN_KEYCHAIN=$keychain" >> "$GITHUB_ENV"
	echo "signing keychain ready"
	;;
delete)
	keychain="${WARREN_SIGN_KEYCHAIN:-}"
	[ -n "$keychain" ] || exit 0
	security delete-keychain "$keychain" 2> /dev/null || true
	rmdir "$(dirname "$keychain")" 2> /dev/null || true
	;;
*)
	echo "::error::usage: $0 create|delete" >&2
	exit 1
	;;
esac
