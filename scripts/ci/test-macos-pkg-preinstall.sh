#!/usr/bin/env bash
#
# Behavioural tests for dist-assets/pkg-scripts/preinstall, the macOS installer
# script that seals the host before an upgrade swaps the app bundle.
#
# Nothing else gates that file. It only ever runs inside a real pkg install, so
# the one regression it can carry, aborting an install that should have
# proceeded, stays invisible until a user double-clicks the installer. On
# 2026-08-14 exactly that shipped: every FIRST install of the macOS pkg failed,
# because the fatal seal ran against the PREVIOUS bundle's warren-setup, which a
# machine without a previous install does not have.
#
# The script under test is the real one, run against stubbed system commands so
# that a developer's machine is never touched: `rm` refuses any operand outside
# the sandbox, and sudo/launchctl/pgrep/pkill are inert.

set -euo pipefail

REPO_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
PREINSTALL="$REPO_ROOT/dist-assets/pkg-scripts/preinstall"

failures=0
sandbox_root=$(mktemp -d)
trap 'rm -rf "$sandbox_root"' EXIT

# Builds a sandbox holding the stub PATH, the log dir and a fake /Applications.
# Pass the exit status the fake warren-setup must return for prepare-restart;
# 3 is its DaemonNotRunning status (mullvad-setup/src/main.rs), which is what an
# upgrade sees when no daemon is left to answer.
make_sandbox() {
    local name=$1 prepare_restart_status=$2 with_old_bundle=$3
    local dir="$sandbox_root/$name"

    mkdir -p "$dir/Applications" "$dir/bin" "$dir/log"
    : > "$dir/setup-calls"

    cat > "$dir/bin/rm" <<'STUB'
#!/usr/bin/env bash
# The script under test removes cache files under absolute /Library paths that
# belong to a real install on this machine. Delete only inside the sandbox.
flags=()
operands=()
for arg in "$@"; do
    case "$arg" in
        -*) flags+=("$arg") ;;
        "$WARREN_TEST_SANDBOX"/*) operands+=("$arg") ;;
        *) echo "$arg" >> "$WARREN_TEST_SANDBOX/rm-refused" ;;
    esac
done
[ ${#operands[@]} -eq 0 ] && exit 0
exec /bin/rm ${flags[@]+"${flags[@]}"} "${operands[@]}"
STUB

    cat > "$dir/bin/sudo" <<'STUB'
#!/usr/bin/env bash
if [ "$1" = "-u" ]; then
    echo "$2 $4" >> "$WARREN_TEST_SANDBOX/sudo-calls"
    shift 2
fi
exec "$@"
STUB

    cat > "$dir/bin/launchctl" <<'STUB'
#!/usr/bin/env bash
echo "$*" >> "$WARREN_TEST_SANDBOX/launchctl-calls"
# `print` answers whether the service is loaded: only when a test leaves the
# old daemon loaded after its unload.
if [ "$1" = print ]; then
    [ -e "$WARREN_TEST_SANDBOX/daemon-stays-loaded" ]
    exit $?
fi
STUB

    # The resolver: answers the address in $WARREN_TEST_SANDBOX/api-ip, or
    # nothing when that file is absent, and records the query in setup-calls
    # so a test can tell whether it came before the seal.
    # With an api-stalls marker it never answers, like a lookup that stalls
    # inside the installer; exec keeps the stall in the one process the
    # script's bound kills.
    cat > "$dir/bin/dscacheutil" <<'STUB'
#!/usr/bin/env bash
echo "dscacheutil $*" >> "$WARREN_TEST_SANDBOX/setup-calls"
[ -e "$WARREN_TEST_SANDBOX/api-stalls" ] && exec sleep 60
if [ -e "$WARREN_TEST_SANDBOX/api-ip" ]; then
    printf 'name: %s\nip_address: %s\n' "$5" "$(cat "$WARREN_TEST_SANDBOX/api-ip")"
fi
STUB

    # No GUI is running, which keeps the script off the root-owned /var/run
    # marker that a shell redirect writes and no stub could intercept.
    printf '#!/usr/bin/env bash\nexit 1\n' > "$dir/bin/pgrep"
    printf '#!/usr/bin/env bash\nexit 1\n' > "$dir/bin/pkill"

    # The script is macOS-only and speaks BSD stat; the suite also runs on
    # Linux, where the same fields are read through GNU stat. /dev/fd entries
    # are symlinks there, so only they are followed.
    cat > "$dir/bin/stat" <<'STUB'
#!/usr/bin/env bash
if [ "$1" = -f ] && /usr/bin/stat --version >/dev/null 2>&1; then
    case "$3" in
        /dev/fd/*) exec /usr/bin/stat -L -c "$2" "$3" ;;
        *) exec /usr/bin/stat -c "$2" "$3" ;;
    esac
fi
exec /usr/bin/stat "$@"
STUB

    chmod +x "$dir/bin/"*

    if [ "$with_old_bundle" = "with-old-bundle" ]; then
        local resources="$dir/Applications/Warren VPN.app/Contents/Resources"
        mkdir -p "$resources"
        # With a swap-on-arm marker, the first root call replaces the binary at
        # the bundle path, the way an admin racing the installer would.
        cat > "$resources/warren-setup" <<STUB
#!/usr/bin/env bash
echo "\$1" >> "$dir/setup-calls"
if [ "\$1" = arm-deadman ] && [ -e "$dir/swap-on-arm" ]; then
    printf '#!/usr/bin/env bash\necho substituted >> "%s/setup-calls"\n' "$dir" > "$resources/.swap"
    chmod 755 "$resources/.swap"
    mv -f "$resources/.swap" "$resources/warren-setup"
fi
[ "\$1" = "prepare-restart" ] && exit $prepare_restart_status
exit 0
STUB
        chmod +x "$resources/warren-setup"
    fi

    echo "$dir"
}

# Runs the real preinstall the way the macOS installer does: $2 is the install
# directory. Echoes the exit status.
run_preinstall() {
    local dir=$1 status=0

    # The script traces to stderr until it redirects itself into preinstall.log,
    # so keep that prologue out of the test output and next to the log.
    mkdir -p "$dir/stage"
    env -i \
        PATH="$dir/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
        HOME="$dir" \
        WARREN_TEST_SANDBOX="$dir" \
        WARREN_LOG_DIR="$dir/log" \
        WARREN_SETUP_STAGE_PARENT="$dir/stage" \
        WARREN_TRUSTED_OWNER_UID="$(id -u)" \
        WARREN_CACHE_DIR="$dir/cache" \
        WARREN_SETTINGS_DIR="$dir/settings" \
        bash "$PREINSTALL" "$dir/package.pkg" "$dir/Applications" \
        2> "$dir/prologue.log" || status=$?

    echo "$status"
}

report() {
    local label=$1 expected=$2 actual=$3 dir=$4
    if [ "$expected" = "$actual" ]; then
        echo "ok - $label"
        return
    fi
    echo "FAIL - $label: expected exit $expected, got $actual"
    echo "--- preinstall.log ---"
    cat "$dir/log/preinstall.log" 2>/dev/null || echo "(no log)"
    echo "----------------------"
    failures=$((failures + 1))
}

assert_setup_called() {
    local label=$1 dir=$2 subcommand=$3
    if grep -qx "$subcommand" "$dir/setup-calls" 2>/dev/null; then
        echo "ok - $label"
    else
        echo "FAIL - $label: '$subcommand' was not called"
        failures=$((failures + 1))
    fi
}

assert_sealed_as_nobody() {
    local label=$1 dir=$2 expected=$3 actual=no
    grep -qx "nobody prepare-restart" "$dir/sudo-calls" 2>/dev/null && actual=yes
    if [ "$expected" = "$actual" ]; then
        echo "ok - $label"
    else
        echo "FAIL - $label: prepare-restart as nobody: expected $expected, got $actual"
        failures=$((failures + 1))
    fi
}

assert_setup_not_called() {
    local label=$1 dir=$2 subcommand=$3
    if grep -qx "$subcommand" "$dir/setup-calls" 2>/dev/null; then
        echo "FAIL - $label: '$subcommand' was called"
        failures=$((failures + 1))
    else
        echo "ok - $label"
    fi
}

# A machine with no previous install has no bundle to seal and no daemon owning
# the host, so there is nothing the guard could protect and the install must
# proceed. This is the case that broke: the fatal prepare-restart cannot succeed
# against a binary that does not exist.
dir=$(make_sandbox fresh-install 0 no-old-bundle)
report "a first install proceeds when no previous bundle exists" 0 "$(run_preinstall "$dir")" "$dir"
assert_setup_not_called "a first install seals nothing" "$dir" prepare-restart
assert_setup_not_called "a first install arms no guard" "$dir" arm-deadman

# An upgrade whose daemon is already gone is the state the seal was trying to
# reach, not a failure. Windows tolerates the same status (MVSETUP_DAEMON_NOT_
# RUNNING in dist-assets/windows/installer.nsh).
dir=$(make_sandbox daemon-not-running 3 with-old-bundle)
report "an upgrade proceeds when no daemon is left to answer" 0 "$(run_preinstall "$dir")" "$dir"
assert_setup_not_called "a tolerated status leaves the guard armed" "$dir" disarm-deadman

# The guard this file exists for: the host could not be sealed, so the install
# must not go on to delete the app and kill the daemon.
dir=$(make_sandbox seal-failed 1 with-old-bundle)
report "an upgrade aborts when the host could not be sealed" 1 "$(run_preinstall "$dir")" "$dir"
assert_setup_called "an aborted install retires the guard" "$dir" disarm-deadman

# The nominal upgrade, which must still arm the guard and unload the old daemon.
dir=$(make_sandbox upgrade 0 with-old-bundle)
report "a nominal upgrade proceeds" 0 "$(run_preinstall "$dir")" "$dir"
assert_setup_called "a nominal upgrade arms the guard" "$dir" arm-deadman
assert_setup_called "a nominal upgrade seals the host" "$dir" prepare-restart
# Since 1.1.32 the daemon admits `prepare-restart` only from root or the wallet
# owner, so the seal sent as `nobody` was refused and every macOS update from
# 1.1.32 aborted (2026-09-24). A warren-setup root alone controls seals as root,
# like the Linux and Windows installers.
assert_sealed_as_nobody "a root-controlled warren-setup seals the host as root" "$dir" no
if [ -e "$dir/Applications/Warren VPN.app" ]; then
    echo "FAIL - a nominal upgrade removes the old bundle"
    failures=$((failures + 1))
else
    echo "ok - a nominal upgrade removes the old bundle"
fi

# An old daemon that survives its unload would see its bundle deleted below and
# take the upgrade for an uninstall, lifting the kill switch and the lockdown.
dir=$(make_sandbox unload-failed 0 with-old-bundle)
touch "$dir/daemon-stays-loaded"
report "an upgrade aborts when the old daemon stays loaded" 1 "$(run_preinstall "$dir")" "$dir"
assert_setup_called "an install aborted over a loaded daemon retires the guard" "$dir" disarm-deadman
if [ -e "$dir/Applications/Warren VPN.app" ]; then
    echo "ok - the bundle of a daemon still loaded is left in place"
else
    echo "FAIL - the bundle of a daemon still loaded is left in place"
    failures=$((failures + 1))
fi

# The previous bundle sits where any admin can replace it. A warren-setup that
# another account can write is never run as root, whatever it would do: that
# would hand the next update's root to whoever planted it. The seal itself runs
# unprivileged and still happens.
dir=$(make_sandbox writable-setup 0 with-old-bundle)
chmod g+w "$dir/Applications/Warren VPN.app/Contents/Resources/warren-setup"
report "an upgrade over a bundle another account can write proceeds" 0 "$(run_preinstall "$dir")" "$dir"
assert_setup_not_called "a writable warren-setup is not run as root" "$dir" arm-deadman
assert_setup_called "the unprivileged seal still runs" "$dir" prepare-restart
assert_sealed_as_nobody "a writable warren-setup seals only as nobody" "$dir" yes

dir=$(make_sandbox writable-bundle 0 with-old-bundle)
chmod o+w "$dir/Applications/Warren VPN.app"
report "an upgrade over a bundle directory another account can write proceeds" 0 "$(run_preinstall "$dir")" "$dir"
assert_setup_not_called "a warren-setup under a writable bundle is not run as root" "$dir" arm-deadman

# Every root call runs the copy taken once from the old bundle, so swapping the
# binary at the bundle path between two calls changes nothing that runs as root.
dir=$(make_sandbox swapped-between-calls 0 with-old-bundle)
touch "$dir/swap-on-arm"
report "an upgrade whose old warren-setup is swapped mid-install proceeds" 0 "$(run_preinstall "$dir")" "$dir"
assert_setup_called "the copy taken before the swap seals the host" "$dir" prepare-restart
assert_setup_not_called "a warren-setup swapped in after the check never runs" "$dir" substituted
if [ -z "$(ls -A "$dir/stage")" ]; then
    echo "ok - the staged copy is removed when the script ends"
else
    echo "FAIL - the staged copy is removed when the script ends"
    failures=$((failures + 1))
fi

# The API address the next daemon start needs. An update seals the host
# before it stops the daemon, so the new daemon starts behind the kill switch,
# where no name resolves: an install that removed the stored address left it
# unable to reach the API and to mint a session token, which walled the host
# until a Disconnect (incidents/2026-12-05-an-in-app-update-while-connected-
# leaves-the-linux-host-blocked-until-a-disconnect.md, workspace).
api_address_file() { # api_address_file <dir>: the stored address, or "absent"
    cat "$1/cache/api-ip-address.txt" 2>/dev/null || echo absent
}

dir=$(make_sandbox keeps-api-address 0 with-old-bundle)
mkdir -p "$dir/cache"
echo "198.51.100.9:443" > "$dir/cache/api-ip-address.txt"
echo "203.0.113.7" > "$dir/api-ip"
report "an upgrade with a stored API address proceeds" 0 "$(run_preinstall "$dir")" "$dir"
if [ "$(api_address_file "$dir")" = "198.51.100.9:443" ] \
    && ! grep -q "api-ip-address" "$dir/rm-refused" 2>/dev/null; then
    echo "ok - an upgrade keeps the stored API address"
else
    echo "FAIL - an upgrade keeps the stored API address: $(api_address_file "$dir"), refused: $(cat "$dir/rm-refused" 2>/dev/null)"
    failures=$((failures + 1))
fi

dir=$(make_sandbox learns-api-address 0 with-old-bundle)
echo "203.0.113.7" > "$dir/api-ip"
report "an upgrade with no stored API address proceeds" 0 "$(run_preinstall "$dir")" "$dir"
if [ "$(api_address_file "$dir")" = "203.0.113.7:443" ]; then
    echo "ok - an upgrade with no stored API address stores the one it resolves"
else
    echo "FAIL - an upgrade with no stored API address stores the one it resolves: $(api_address_file "$dir")"
    failures=$((failures + 1))
fi
# After the seal no name resolves any more: the lookup has to come first.
if [ "$(grep -m1 -E '^(dscacheutil|prepare-restart)' "$dir/setup-calls" | cut -d' ' -f1)" = dscacheutil ]; then
    echo "ok - the API address is resolved before the host is sealed"
else
    echo "FAIL - the API address is resolved before the host is sealed: $(tr '\n' ' ' < "$dir/setup-calls")"
    failures=$((failures + 1))
fi

dir=$(make_sandbox resolves-nothing 0 with-old-bundle)
report "an upgrade on a host that resolves nothing proceeds" 0 "$(run_preinstall "$dir")" "$dir"
if [ "$(api_address_file "$dir")" = absent ]; then
    echo "ok - a host that resolves nothing stores no API address"
else
    echo "FAIL - a host that resolves nothing stores no API address: $(api_address_file "$dir")"
    failures=$((failures + 1))
fi

# The first macOS update that ran this lookup (topic 267, 1.1.63 to 1.1.65)
# stored nothing and its log only read `ip=`, which cannot tell a stalled
# lookup from an empty answer. The log has to say which.
if grep -q "resolved to no address" "$dir/log/preinstall.log"; then
    echo "ok - a lookup that answers no address is named in the log"
else
    echo "FAIL - a lookup that answers no address is named in the log"
    failures=$((failures + 1))
fi

dir=$(make_sandbox lookup-stalls 0 with-old-bundle)
touch "$dir/api-stalls"
report "an upgrade whose API lookup stalls proceeds" 0 "$(run_preinstall "$dir")" "$dir"
if [ "$(api_address_file "$dir")" = absent ] \
    && grep -q "did not resolve within 5 s" "$dir/log/preinstall.log"; then
    echo "ok - a stalled lookup stores nothing and is named in the log"
else
    echo "FAIL - a stalled lookup stores nothing and is named in the log: $(api_address_file "$dir")"
    failures=$((failures + 1))
fi

if [ "$failures" -ne 0 ]; then
    echo "$failures assertion(s) failed"
    exit 1
fi
echo "All preinstall assertions passed"
