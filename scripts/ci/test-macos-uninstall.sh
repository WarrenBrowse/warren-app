#!/usr/bin/env bash
#
# Behavioural tests for dist-assets/uninstall_macos.sh, the uninstaller the
# daemon runs on its own when the app bundle disappears.
#
# Moving the app to the Trash is how a Mac user reinstalls it as much as how
# they remove it, and the daemon then runs this script with --yes. The settings
# directory holds the wallet's recovery phrase, which is the account itself: on
# 2026-12-20 a reinstall of the production app that way erased a paid account.
#
# The script under test is the real one, run against stubs that only record:
# `rm` deletes nothing, `sudo` refuses to run anything by absolute path (the
# installed app's own tools), and launchctl, pkill, pkgutil and osascript are
# inert, so the machine running the suite is never touched.

set -euo pipefail

REPO_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
UNINSTALL="$REPO_ROOT/dist-assets/uninstall_macos.sh"

failures=0
sandbox_root=$(mktemp -d)
trap 'rm -rf "$sandbox_root"' EXIT

make_sandbox() {
    local dir="$sandbox_root/$1"
    mkdir -p "$dir/bin"
    : > "$dir/rm-calls"

    cat > "$dir/bin/rm" <<'STUB'
#!/usr/bin/env bash
for arg in "$@"; do
    case "$arg" in
        -*) ;;
        *) echo "$arg" >> "$WARREN_TEST_SANDBOX/rm-calls" ;;
    esac
done
STUB

    cat > "$dir/bin/sudo" <<'STUB'
#!/usr/bin/env bash
case "$1" in
    /*) echo "$*" >> "$WARREN_TEST_SANDBOX/sudo-refused"; exit 0 ;;
esac
exec "$@"
STUB

    for tool in launchctl pkill pkgutil osascript security; do
        printf '#!/usr/bin/env bash\necho "%s $*" >> "$WARREN_TEST_SANDBOX/tool-calls"\n' \
            "$tool" > "$dir/bin/$tool"
    done
    chmod +x "$dir/bin/"*

    cp "$UNINSTALL" "$dir/uninstall.sh"
    echo "$dir"
}

# Runs the real script with the given arguments, its answers to the prompts on
# stdin. Echoes the exit status.
run_uninstall() {
    local dir=$1 answers=$2 status=0
    shift 2
    printf '%s' "$answers" | env -i \
        PATH="$dir/bin:/usr/bin:/bin" \
        HOME="$dir" \
        WARREN_TEST_SANDBOX="$dir" \
        bash "$dir/uninstall.sh" "$@" > "$dir/output.log" 2>&1 || status=$?
    echo "$status"
}

pass() {
    echo "ok - $1"
}

fail() {
    echo "FAIL - $1"
    echo "--- output ---"
    cat "$2/output.log" 2>/dev/null || echo "(no output)"
    echo "--- rm asked for ---"
    cat "$2/rm-calls"
    echo "--------------"
    failures=$((failures + 1))
}

asked_to_delete() {
    grep -qxF "$2" "$1/rm-calls"
}

asked_to_delete_gui_settings() {
    grep -q "/Library/Application Support/Warren VPN\$" "$1/rm-calls"
}

# The recovery phrase lives in the System Keychain, out of the settings directory.
asked_to_erase_phrase() {
    grep -qsxF "security delete-generic-password -s com.warrenbrowse.vpn.daemon -a warren_mnemonic /Library/Keychains/System.keychain" \
        "$1/tool-calls"
}

dir=$(make_sandbox from-daemon)
status=$(run_uninstall "$dir" "" --yes --from-daemon)
if [ "$status" = 0 ]; then
    pass "an uninstall the daemon starts runs to the end"
else
    fail "an uninstall the daemon starts runs to the end: exit $status" "$dir"
fi
if asked_to_delete "$dir" /etc/warren-vpn; then
    fail "an app moved to the Trash keeps the settings, and with them the account" "$dir"
else
    pass "an app moved to the Trash keeps the settings, and with them the account"
fi
if asked_to_delete_gui_settings "$dir"; then
    fail "an app moved to the Trash keeps the GUI settings" "$dir"
else
    pass "an app moved to the Trash keeps the GUI settings"
fi
if asked_to_erase_phrase "$dir"; then
    fail "an app moved to the Trash keeps the recovery phrase in the keychain" "$dir"
else
    pass "an app moved to the Trash keeps the recovery phrase in the keychain"
fi
if asked_to_delete "$dir" /Library/LaunchDaemons/com.warrenbrowse.vpn.daemon.plist \
    && asked_to_delete "$dir" "/Applications/Warren VPN.app" \
    && asked_to_delete "$dir" /usr/local/bin/warren; then
    pass "an app moved to the Trash still loses its daemon, bundle and CLI"
else
    fail "an app moved to the Trash still loses its daemon, bundle and CLI" "$dir"
fi
if asked_to_delete "$dir" /var/log/warren-vpn; then
    pass "an app moved to the Trash still loses its logs"
else
    fail "an app moved to the Trash still loses its logs" "$dir"
fi

dir=$(make_sandbox confirmed)
run_uninstall "$dir" $'y\ny\ny\n' > /dev/null
if asked_to_delete "$dir" /etc/warren-vpn; then
    pass "an uninstall the user confirms deletes the settings"
else
    fail "an uninstall the user confirms deletes the settings" "$dir"
fi
if asked_to_erase_phrase "$dir"; then
    pass "an uninstall the user confirms erases the recovery phrase from the keychain"
else
    fail "an uninstall the user confirms erases the recovery phrase from the keychain" "$dir"
fi
if grep -q "recovery phrase" "$dir/output.log"; then
    pass "the settings prompt says the recovery phrase goes with them"
else
    fail "the settings prompt says the recovery phrase goes with them" "$dir"
fi

dir=$(make_sandbox declined)
run_uninstall "$dir" $'y\ny\nn\n' > /dev/null
if asked_to_delete "$dir" /etc/warren-vpn; then
    fail "an uninstall that declines the settings prompt keeps them" "$dir"
else
    pass "an uninstall that declines the settings prompt keeps them"
fi
if asked_to_erase_phrase "$dir"; then
    fail "an uninstall that declines the settings prompt keeps the recovery phrase" "$dir"
else
    pass "an uninstall that declines the settings prompt keeps the recovery phrase"
fi

if [ "$failures" -ne 0 ]; then
    echo "$failures assertion(s) failed"
    exit 1
fi
echo "All uninstall assertions passed"
