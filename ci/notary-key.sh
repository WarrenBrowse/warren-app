#!/usr/bin/env bash
# The App Store Connect API key the macOS release notarizes with, as a file.
#
#   bash ci/notary-key.sh write   decodes APPSTORECONNECT_API_KEY_B64 (base64
#                                 of the .p8) into a file only the runner user
#                                 can read, and hands its path to the next
#                                 steps as APPSTORECONNECT_API_KEY_PATH
#   bash ci/notary-key.sh wipe    removes that file and its directory
#
# build.sh reads APPSTORECONNECT_API_KEY_PATH with the key id and the issuer
# (scripts/utils/notarytool-auth.sh). The key never reaches the log.
set -euo pipefail

case "${1:-}" in
write)
	if [ -z "${APPSTORECONNECT_API_KEY_B64:-}" ]; then
		echo "::error::APPSTORECONNECT_API_KEY_B64 is not set" >&2
		exit 1
	fi
	if [ -z "${GITHUB_ENV:-}" ]; then
		echo "::error::GITHUB_ENV is not set: run this as a workflow step" >&2
		exit 1
	fi
	umask 077
	dir="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/warren-notary-XXXXXX")"
	key="$dir/AuthKey.p8"
	printf '%s' "$APPSTORECONNECT_API_KEY_B64" | base64 -d > "$key"
	echo "APPSTORECONNECT_API_KEY_PATH=$key" >> "$GITHUB_ENV"
	;;
wipe)
	key="${APPSTORECONNECT_API_KEY_PATH:-}"
	if [ -n "$key" ]; then
		rm -f "$key"
		# rmdir, never rm -r: the directory is removed only when this key was
		# all it held.
		rmdir "$(dirname "$key")" 2> /dev/null || true
	fi
	;;
*)
	echo "::error::usage: $0 write|wipe" >&2
	exit 1
	;;
esac
