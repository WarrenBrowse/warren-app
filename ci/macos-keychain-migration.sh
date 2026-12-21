#!/usr/bin/env bash
# Updates a real Mac from one released production client to another and proves the account
# survives with its recovery phrase in the System Keychain under the daemon's signing identifier:
# the address before and after is the same, and a restart of the daemon still reads it. The app
# (pkg) moves the phrase out of the clear file its releases up to 1.1.79 kept it in; the headless
# bundle (warren-cli releases) moves it from the keychain service its releases up to 1.1.79 used.
# Nothing is printed that names the account: only whether two addresses match.
#
#   bash ci/macos-keychain-migration.sh <app|headless> <from-version> <to-version>
#
# Needs passwordless sudo and a Mac nobody uses: a hosted macOS runner.
set -euo pipefail

kind="${1:?usage: $0 <app|headless> <from-version> <to-version>}"
from="${2:?usage: $0 <app|headless> <from-version> <to-version>}"
to="${3:?usage: $0 <app|headless> <from-version> <to-version>}"
repo="${GITHUB_REPOSITORY:-WarrenBrowse/warren-app}"
work="${RUNNER_TEMP:-/tmp}/keychain-migration"
mkdir -p "$work"

service=com.warrenbrowse.vpn.daemon
pre_release_service=net.warrenvpn.daemon
clear_file=/etc/warren-vpn/secrets/warren_mnemonic.txt
case "$kind" in
app)
	cli=/usr/local/bin/warren
	label=com.warrenbrowse.vpn.daemon
	plist=/Library/LaunchDaemons/com.warrenbrowse.vpn.daemon.plist
	log=/var/log/warren-vpn/daemon.log
	;;
headless)
	cli=/opt/warren/bin/warren
	label=com.warren.daemon
	plist=/Library/LaunchDaemons/com.warren.daemon.plist
	log=/var/log/warren-daemon.log
	;;
*)
	echo "unknown client kind: $kind" >&2
	exit 2
	;;
esac

failed=0
expect() {
	if [[ "$2" == "$3" ]]; then
		echo "ok    $1"
	else
		echo "FAIL  $1: wanted '$2', got '$3'"
		failed=1
	fi
}

install_app() {
	local version="$1" pkg="$work/WarrenVPN-$1-macos-universal.pkg"
	gh release download "v$version" --repo "$repo" --pattern "WarrenVPN-$version-macos-universal.pkg" \
		--dir "$work" --clobber
	sudo installer -pkg "$pkg" -target / > /dev/null
}

# The installer refuses a bundle in a tree another account can change, which a runner's home is.
install_headless() {
	local version="$1" name="warren-headless-$1-macos-universal"
	local dir="/private/var/tmp/warren-keychain-migration/headless-$version"
	gh release download "daemon-v$version" --repo WarrenBrowse/warren-cli --pattern "$name.tar.gz" \
		--dir "$work" --clobber
	sudo install -d -m 0755 -o root -g wheel /private/var/tmp/warren-keychain-migration "$dir"
	sudo tar -xzf "$work/$name.tar.gz" -C "$dir"
	sudo chown -R root:wheel "$dir"
	(cd "$dir/$name" && sudo ./install.sh > /dev/null)
}

install_release() {
	"install_$kind" "$1"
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
	sudo tail -40 "$log" >&2 || true
	exit 1
}

# The hash of the account's address, so the log can compare two of them without naming either.
address_hash() {
	{ "$1" 2> /dev/null || true; } | awk '/^Address:/ && !seen { print $2; seen = 1 }' | shasum -a 256 | cut -c1-16
}
account_get() { "$cli" account get; }
account_create() { "$cli" account create; }

# Attributes only: `security` prints the phrase with -w or -g, neither of which is passed.
keychain_holds() {
	sudo security find-generic-password -s "$1" -a warren_mnemonic /Library/Keychains/System.keychain \
		> /dev/null 2>&1 && echo yes || echo no
}

no_address="$(printf '' | shasum -a 256 | cut -c1-16)"

install_release "$from"
created="$(address_hash account_create)"
if [[ "$created" == "$no_address" ]]; then
	echo "::error::$from created no account" >&2
	exit 1
fi
if [[ "$kind" == app ]]; then
	expect "$from keeps the phrase in the clear file" "yes" "$(sudo test -s "$clear_file" && echo yes || echo no)"
else
	expect "$from keeps the phrase under the pre-release keychain service" "yes" "$(keychain_holds "$pre_release_service")"
fi

install_release "$to"
expect "$to signs in the same account" "$created" "$(address_hash account_get)"
expect "$to holds the phrase under its signing identifier" "yes" "$(keychain_holds "$service")"
if [[ "$kind" == app ]]; then
	expect "$to erased the clear file" "gone" "$(sudo test -e "$clear_file" && echo present || echo gone)"
	expect "$to starts its daemon without the plaintext override" "0" \
		"$(sudo plutil -p "$plist" | grep -c WARREN_USE_PLAINTEXT_STORAGE || true)"
else
	expect "$to removed the item under the pre-release service" "no" "$(keychain_holds "$pre_release_service")"
fi

sudo launchctl kickstart -k "system/$label"
sleep 3
wait_for_daemon
expect "a restarted $to daemon reads the same account from the keychain" "$created" "$(address_hash account_get)"

exit "$failed"
