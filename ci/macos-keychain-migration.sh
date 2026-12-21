#!/usr/bin/env bash
# Updates a real Mac from one released production pkg to another and proves the account survives
# with its recovery phrase moved out of the clear: the address before and after is the same, the
# clear file is gone, the System Keychain holds the phrase, and a restart of the daemon still reads
# it. Nothing is printed that names the account: only whether two addresses match.
#
#   bash ci/macos-keychain-migration.sh <from-version> <to-version>
#
# Needs passwordless sudo and a Mac nobody uses: a hosted macOS runner.
set -euo pipefail

from="${1:?usage: $0 <from-version> <to-version>}"
to="${2:?usage: $0 <from-version> <to-version>}"
repo="${GITHUB_REPOSITORY:-WarrenBrowse/warren-app}"
work="${RUNNER_TEMP:-/tmp}/keychain-migration"
mkdir -p "$work"

clear_file=/etc/warren-vpn/secrets/warren_mnemonic.txt
plist=/Library/LaunchDaemons/com.warrenbrowse.vpn.daemon.plist
service=com.warrenbrowse.vpn.daemon
cli=/usr/local/bin/warren

failed=0
expect() {
	if [[ "$2" == "$3" ]]; then
		echo "ok    $1"
	else
		echo "FAIL  $1: wanted '$2', got '$3'"
		failed=1
	fi
}

install_pkg() {
	local version="$1" pkg="$work/WarrenVPN-$1-macos-universal.pkg"
	gh release download "v$version" --repo "$repo" --pattern "WarrenVPN-$version-macos-universal.pkg" \
		--dir "$work" --clobber
	sudo installer -pkg "$pkg" -target / > /dev/null
	wait_for_daemon
}

wait_for_daemon() {
	local _
	for _ in $(seq 1 90); do
		if "$cli" account get > /dev/null 2>&1 || "$cli" status > /dev/null 2>&1; then
			return 0
		fi
		sleep 2
	done
	echo "::error::the daemon did not answer within three minutes" >&2
	sudo tail -40 /var/log/warren-vpn/daemon.log >&2 || true
	exit 1
}

# The hash of the account's address, so the log can compare two of them without naming either.
address_hash() {
	{ "$1" 2> /dev/null || true; } | awk '/^Address:/ && !seen { print $2; seen = 1 }' | shasum -a 256 | cut -c1-16
}
account_get() { "$cli" account get; }
account_create() { "$cli" account create; }

no_address="$(printf '' | shasum -a 256 | cut -c1-16)"

install_pkg "$from"
created="$(address_hash account_create)"
if [[ "$created" == "$no_address" ]]; then
	echo "::error::$from created no account" >&2
	exit 1
fi
expect "$from keeps the phrase in the clear file" "yes" "$(sudo test -s "$clear_file" && echo yes || echo no)"

install_pkg "$to"
expect "$to signs in the same account" "$created" "$(address_hash account_get)"
expect "$to erased the clear file" "gone" "$(sudo test -e "$clear_file" && echo present || echo gone)"
expect "$to holds the phrase in the System Keychain" "yes" \
	"$(sudo security find-generic-password -s "$service" -a warren_mnemonic /Library/Keychains/System.keychain > /dev/null 2>&1 && echo yes || echo no)"
expect "$to starts its daemon without the plaintext override" "0" \
	"$(sudo plutil -p "$plist" | grep -c WARREN_USE_PLAINTEXT_STORAGE || true)"

sudo launchctl kickstart -k "system/$service"
sleep 3
wait_for_daemon
expect "a restarted $to daemon reads the same account from the keychain" "$created" "$(address_hash account_get)"

exit "$failed"
