#!/usr/bin/env bash
# Proves on a real Mac that a System Keychain item the daemon stores stays readable by the next
# release signed with the same Developer ID, and only by it: an update must never cost the user
# the recovery phrase the keychain holds.
#
#   bash ci/macos-keychain-acl/check.sh <identity>
#
# Builds the probe twice (two code hashes, as two releases have), signs both with <identity> under
# one identifier, as the release signs warren-daemon, and a third copy ad hoc. Each step installs
# one copy at the same path and runs it as root under launchd, outside any user session, the way
# the LaunchDaemon runs the daemon. Needs passwordless sudo: a hosted macOS runner.
set -euo pipefail

identity="${1:?usage: $0 <codesigning identity>}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"

lock_version() {
	awk '/^name = "security-framework"$/ { getline; gsub(/"/, "", $3); print $3; exit }' "$1"
}
daemon_sf="$(lock_version "$repo/Cargo.lock")"
probe_sf="$(lock_version "$here/Cargo.lock")"
if [[ -z "$daemon_sf" || "$daemon_sf" != "$probe_sf" ]]; then
	echo "::error::the probe builds security-framework $probe_sf, the daemon $daemon_sf: align ci/macos-keychain-acl" >&2
	exit 1
fi

out="${RUNNER_TEMP:-/tmp}/keychain-acl-builds"
mkdir -p "$out"
for build in a b; do
	WARREN_KEYCHAIN_PROBE_BUILD="$build" cargo build --quiet --release --locked \
		--manifest-path "$here/Cargo.toml" --target-dir "$out/target-$build"
	cp "$out/target-$build/release/macos-keychain-acl-probe" "$out/probe-$build"
	codesign --force --options runtime --timestamp=none --identifier com.warrenbrowse.vpn.daemon.acl-test \
		--sign "$identity" ${WARREN_SIGN_KEYCHAIN:+--keychain "$WARREN_SIGN_KEYCHAIN"} "$out/probe-$build"
done
cp "$out/probe-b" "$out/probe-adhoc"
codesign --force --sign - --identifier com.warrenbrowse.vpn.daemon.acl-test "$out/probe-adhoc"
if [[ "$(codesign -dvvv "$out/probe-a" 2>&1 | grep '^CDHash=')" == "$(codesign -dvvv "$out/probe-b" 2>&1 | grep '^CDHash=')" ]]; then
	echo "::error::the two builds share one code hash, so the check would prove nothing" >&2
	exit 1
fi

service="com.warrenbrowse.vpn.daemon.acl-test"
account="warren_mnemonic"
work=/private/var/tmp/warren-keychain-acl
installed="$work/warren-daemon"
label="com.warrenbrowse.vpn.keychain-acl-test"
sudo mkdir -p "$work"

install_copy() {
	sudo cp "$1" "$installed"
	sudo chown root:wheel "$installed"
	sudo chmod 755 "$installed"
}

# Runs <program> <args> as a root launchd job and prints the line it wrote.
as_daemon() {
	local plist="$work/job.plist" log="$work/job.out" arguments="" arg
	for arg in "$@"; do arguments+="<string>$arg</string>"; done
	sudo tee "$plist" > /dev/null <<-EOF
		<?xml version="1.0" encoding="UTF-8"?>
		<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
		<plist version="1.0"><dict>
		<key>Label</key><string>$label</string>
		<key>ProgramArguments</key><array>$arguments</array>
		<key>UserName</key><string>root</string>
		<key>RunAtLoad</key><true/>
		<key>StandardOutPath</key><string>$log</string>
		<key>StandardErrorPath</key><string>$log</string>
		</dict></plist>
	EOF
	sudo chown root:wheel "$plist"
	sudo chmod 644 "$plist"
	sudo rm -f "$log"
	sudo launchctl bootstrap system "$plist"
	local _
	for _ in $(seq 1 60); do
		if sudo test -s "$log" && ! sudo launchctl print "system/$label" 2> /dev/null | grep -q 'state = running'; then
			break
		fi
		sleep 0.5
	done
	sudo launchctl bootout "system/$label" 2> /dev/null || true
	sudo cat "$log" 2> /dev/null | tail -1
}

failed=0
expect() {
	local what="$1" want="$2" got="$3"
	# shellcheck disable=SC2053 # want is a glob on purpose ("ERR *")
	if [[ "$got" == $want ]]; then
		echo "ok    $what ($got)"
	else
		echo "FAIL  $what: wanted '$want', got '$got'"
		failed=1
	fi
}
note() { echo "info  $1 ($2)"; }

install_copy "$out/probe-a"
as_daemon "$installed" delete "$service" "$account" > /dev/null
expect "a release stores the phrase" "OK" "$(as_daemon "$installed" write "$service" "$account" first)"

install_copy "$out/probe-b"
expect "the next release, same Developer ID, reads it" "OK match=true" \
	"$(as_daemon "$installed" read "$service" "$account" first)"
expect "the next release replaces it" "OK" "$(as_daemon "$installed" write "$service" "$account" second)"

install_copy "$out/probe-a"
expect "an older release reads what a newer one stored" "OK match=true" \
	"$(as_daemon "$installed" read "$service" "$account" second)"

install_copy "$out/probe-adhoc"
expect "a copy outside the Developer ID is refused" "ERR *" "$(as_daemon "$installed" read "$service" "$account" second)"
note "an unsigned copy asking to delete it" "$(as_daemon "$installed" delete "$service" "$account")"

install_copy "$out/probe-b"
note "the item after that delete" "$(as_daemon "$installed" read "$service" "$account" second)"
expect "the release can still store after it" "OK" "$(as_daemon "$installed" write "$service" "$account" third)"
note "/usr/bin/security, as root, deleting it" \
	"$(as_daemon /usr/bin/security delete-generic-password -s "$service" -a "$account" /Library/Keychains/System.keychain 2>&1 | tail -1)"
note "the item after that delete" "$(as_daemon "$installed" read "$service" "$account" third)"

as_daemon "$installed" delete "$service" "$account" > /dev/null
sudo rm -rf "$work"
exit "$failed"
