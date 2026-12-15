#!/usr/bin/env bash
# Tests for ci/publish-to-update-host.sh against a stand-in for the update
# host's receiver (warren-updates-receive: list, put, prune), reached through
# a stub `ssh` on PATH that records how it was called.
#
#   bash ci/test-publish-to-update-host.sh
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$SCRIPT_DIR/publish-to-update-host.sh"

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

# A work tree with the release files, the signed manifests, the stub ssh and
# the receiver's root directory.
setup() { # setup <version> <prefix>
	work="$(mktemp -d)"
	mkdir -p "$work/release-files" "$work/signed" "$work/bin" "$work/host"
	local f
	for f in "$2-$1-x86_64.deb" "$2-$1-macos-universal.pkg" "$2-$1-android-mapping.txt.gz"; do
		printf '%s' "installer $f" > "$work/release-files/$f"
	done
	for f in SHA256SUMS SHA256SUMS.sshsig install.sh; do
		printf '%s' "$f" > "$work/release-files/$f"
	done
	printf '{}' > "$work/signed/linux.json"
	printf '{}' > "$work/signed/macos.json"
	cat > "$work/bin/ssh" << 'STUB'
#!/usr/bin/env bash
# Records the options and the identity it was handed, refuses a host key alias
# the pinned file does not carry (as StrictHostKeyChecking=yes would), then
# plays the receiver with the last argument.
printf '%s\n' "$*" >> "$STUB_LOG"
prev="" alias="" known=""
for a in "$@"; do
	case "$prev" in -i) cat "$a" >> "$STUB_KEYS" ;; esac
	case "$a" in HostKeyAlias=*) alias="${a#*=}" ;; UserKnownHostsFile=*) known="${a#*=}" ;; esac
	prev="$a"
done
awk -v a="$alias" '$1 == a { found = 1 } END { exit !found }' "$known" ||
	{ echo "Host key verification failed." >&2; exit 255; }
command="${!#}"
set -- $command
[ "$1" = warren-updates-receive ] || { echo "not the receiver: $command" >&2; exit 2; }
verb="$2" dir="$3"
case "$dir" in desktop | desktop/beta) ;; *) echo "bad dir $dir" >&2; exit 2 ;; esac
root="$STUB_HOST/$dir"
case "$verb" in
list) [ -d "$root" ] && ls -ln "$root" ;;
put)
	[ -n "${STUB_FAIL_PUT:-}" ] && { cat > /dev/null; exit 1; }
	mkdir -p "$root" && tar -xf - -C "$root"
	;;
prune)
	for f in "$root"/*; do
		name="${f##*/}"
		case "$name" in WarrenVPN*.pkg | WarrenVPN*.deb | WarrenVPN*.exe) ;; *) continue ;; esac
		case "$name" in "$4"*) ;; *) rm -f -- "$f" ;; esac
	done
	;;
*) exit 2 ;;
esac
STUB
	chmod +x "$work/bin/ssh"
}

# Both channels' credentials are always set, each to its own values, so a
# connection made with the other channel's shows. BETA_* or PROD_* set to an
# empty string blanks one of them.
publish() { # publish <channel> <version> <prefix>
	(
		cd "$work" &&
			PATH="$work/bin:$PATH" STUB_LOG="$work/ssh.log" STUB_KEYS="$work/keys.log" STUB_HOST="$work/host" \
				WARREN_UPDATES_SSH_KEY="${BETA_KEY-beta-not-a-key}" \
				WARREN_UPDATES_SSH_HOST="${BETA_HOST-beta-updates.example}" \
				WARREN_UPDATES_SSH_USER="${BETA_USER-beta-deploy}" \
				WARREN_UPDATES_SSH_KEY_PROD="${PROD_KEY-prod-not-a-key}" \
				WARREN_UPDATES_SSH_HOST_PROD="${PROD_HOST-prod-updates.example}" \
				WARREN_UPDATES_SSH_USER_PROD="${PROD_USER-prod-deploy}" \
				WARREN_CHANNEL="$1" \
				bash "$SCRIPT" release-files signed "$3" "$2"
	) > "$work/out" 2>&1
}

# Every connection of the run went to <user@host> with <key>, pinned to <alias>.
connected_only_as() { # connected_only_as <user@host> <key> <alias>
	[ -s "$work/ssh.log" ] &&
		! grep -v -q -- " $1 warren-updates-receive " "$work/ssh.log" &&
		! grep -v -q -- "-o HostKeyAlias=$3 " "$work/ssh.log" &&
		! grep -v -q -x -- "$2" "$work/keys.log"
}

echo "a beta release lands in desktop/beta, manifests included"
setup 1.2.3 WarrenVPN-Beta
mkdir -p "$work/host/desktop/beta" &&
	printf 'old' > "$work/host/desktop/beta/WarrenVPN-Beta-1.2.2-macos-universal.pkg"
publish beta 1.2.3 WarrenVPN-Beta
check "the script succeeds" 0 "$?"
for f in WarrenVPN-Beta-1.2.3-x86_64.deb WarrenVPN-Beta-1.2.3-macos-universal.pkg SHA256SUMS SHA256SUMS.sshsig install.sh linux.json macos.json; do
	[ -f "$work/host/desktop/beta/$f" ]
	check "$f is on the host" 0 "$?"
done
[ -e "$work/host/desktop/beta/WarrenVPN-Beta-1.2.3-android-mapping.txt.gz" ]
check "the R8 mapping stays off the host" 1 "$?"
[ -e "$work/host/desktop/beta/WarrenVPN-Beta-1.2.2-macos-universal.pkg" ]
check "the previous version's installer is pruned" 1 "$?"
[ -e "$work/host/desktop/linux.json" ]
check "nothing lands in the prod directory" 1 "$?"
grep -q 'prune desktop/beta WarrenVPN-Beta-1.2.3-$' "$work/ssh.log"
check "the prune keeps exactly this version" 0 "$?"
last_put="$(grep -n 'put desktop/beta' "$work/ssh.log" | tail -1 | cut -d: -f1)"
prune_line="$(grep -n 'prune' "$work/ssh.log" | cut -d: -f1)"
[ "$last_put" -lt "$prune_line" ]
check "the prune comes after every upload" 0 "$?"
grep -v -q 'StrictHostKeyChecking=yes' "$work/ssh.log"
check "every connection checks the host key" 1 "$?"
grep -q 'accept-new\|StrictHostKeyChecking=no' "$work/ssh.log"
check "no connection trusts an unknown host key" 1 "$?"
connected_only_as beta-deploy@beta-updates.example beta-not-a-key warren-updates-beta
check "every connection uses the beta host, key and host key pin" 0 "$?"
grep -q -- '-o UserKnownHostsFile=.*update-host.known_hosts' "$work/ssh.log"
check "the pinned keys come from the repository" 0 "$?"
grep -q 'not-a-key' "$work/out"
check "the private key never reaches the log" 1 "$?"
rm -rf "$work"

echo "an installer already on the host is not sent again"
setup 1.2.3 WarrenVPN-Beta
mkdir -p "$work/host/desktop/beta"
cp "$work/release-files/WarrenVPN-Beta-1.2.3-macos-universal.pkg" "$work/host/desktop/beta/"
publish beta 1.2.3 WarrenVPN-Beta
check "the script succeeds" 0 "$?"
grep -q 'WarrenVPN-Beta-1.2.3-macos-universal.pkg' "$work/out" && ! grep -q 'streamed WarrenVPN-Beta-1.2.3-macos-universal.pkg' "$work/out"
check "the present installer is skipped" 0 "$?"
grep -q 'streamed WarrenVPN-Beta-1.2.3-x86_64.deb' "$work/out"
check "the missing one is streamed" 0 "$?"
rm -rf "$work"

echo "a prod release lands in desktop, on the production host"
setup 2.0.0 WarrenVPN
publish prod 2.0.0 WarrenVPN
check "the script succeeds" 0 "$?"
[ -f "$work/host/desktop/WarrenVPN-2.0.0-macos-universal.pkg" ] && [ -f "$work/host/desktop/macos.json" ]
check "installer and manifest are in desktop" 0 "$?"
[ -e "$work/host/desktop/beta" ]
check "the beta directory is untouched" 1 "$?"
connected_only_as prod-deploy@prod-updates.example prod-not-a-key warren-updates-prod
check "every connection uses the production host, key and host key pin" 0 "$?"
grep -q 'beta-' "$work/ssh.log" "$work/keys.log"
check "no beta credential is ever used" 1 "$?"
grep -q 'not-a-key' "$work/out"
check "the private key never reaches the log" 1 "$?"
rm -rf "$work"

echo "the two channels pin different host keys"
pinned="$SCRIPT_DIR/update-host.known_hosts"
for a in warren-updates-beta warren-updates-prod; do
	awk -v a="$a" '$1 == a && $2 == "ssh-ed25519" { found = 1 } END { exit !found }' "$pinned"
	check "$a pins an ed25519 host key" 0 "$?"
done
awk '!/^#/ { seen[$2 " " $3] = seen[$2 " " $3] " " $1 } END { for (k in seen) if (split(seen[k], x, " ") > 1) exit 1 }' "$pinned"
check "no host key is pinned for both channels" 0 "$?"

echo "a prod release with no production key never falls back to the beta one"
setup 2.0.0 WarrenVPN
PROD_KEY='' publish prod 2.0.0 WarrenVPN
check "the run is skipped, not failed" 0 "$?"
grep -q '::warning::.*WARREN_UPDATES_SSH_KEY_PROD' "$work/out"
check "a warning names the missing production secret" 0 "$?"
[ -s "$work/ssh.log" ]
check "nothing connects" 1 "$?"
[ -e "$work/host/desktop" ]
check "nothing is published" 1 "$?"
rm -rf "$work"

echo "a beta release with no beta key never falls back to the production one"
setup 1.2.3 WarrenVPN-Beta
BETA_KEY='' publish beta 1.2.3 WarrenVPN-Beta
check "the run is skipped, not failed" 0 "$?"
grep -q '::warning::.*WARREN_UPDATES_SSH_KEY ' "$work/out"
check "a warning names the missing beta secret" 0 "$?"
[ -s "$work/ssh.log" ]
check "nothing connects" 1 "$?"
rm -rf "$work"

echo "a production key with no production host fails before connecting"
setup 2.0.0 WarrenVPN
PROD_HOST='' publish prod 2.0.0 WarrenVPN
check "the script fails" 1 "$?"
grep -q '::error::.*WARREN_UPDATES_SSH_HOST_PROD' "$work/out"
check "the error names the missing production secret" 0 "$?"
[ -s "$work/ssh.log" ]
check "nothing connects" 1 "$?"
rm -rf "$work"

echo "a failed upload publishes no manifest"
setup 1.2.3 WarrenVPN-Beta
(
	export STUB_FAIL_PUT=1
	publish beta 1.2.3 WarrenVPN-Beta
)
check "the script fails" 1 "$?"
[ -e "$work/host/desktop/beta/linux.json" ]
check "no manifest points at a missing installer" 1 "$?"
grep -q 'prune' "$work/ssh.log"
check "nothing is pruned" 1 "$?"
rm -rf "$work"

echo "an unknown channel is refused"
setup 1.2.3 WarrenVPN
publish staging 1.2.3 WarrenVPN
check "the script fails" 1 "$?"
[ -s "$work/ssh.log" ]
check "before connecting" 1 "$?"
rm -rf "$work"

echo
echo "$checks checks, $failures failed"
[ "$failures" = 0 ]
