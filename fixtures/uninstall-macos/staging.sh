#!/usr/bin/env bash

set -ue

ASSUMEYES="n"
FROMDAEMON="n"

while [[ "$#" -gt 0 ]]; do
    case $1 in
        --yes) ASSUMEYES="y";;
        --from-daemon) FROMDAEMON="y";;
        *)
            echo "Unknown parameter: $1"
            exit 1
            ;;
    esac
    shift
done

[[ $ASSUMEYES == "y" ]] || read -r -p "Are you sure you want to stop and uninstall Warren VPN Staging? (y/n) "
if [[ $ASSUMEYES == "y" || "$REPLY" =~ [Yy]$ ]]; then
    echo "Uninstalling Warren VPN Staging ..."
else
    echo "Aborting uninstall"
    exit 0
fi

echo "Stopping GUI process ..."
sudo pkill -x "Warren VPN Staging" || echo "No GUI process found"

echo "Stopping and unloading warren-daemon system daemon ..."
DAEMON_PLIST_PATH="/Library/LaunchDaemons/com.warrenbrowse.vpn.staging.daemon.plist"
sudo launchctl unload -w "$DAEMON_PLIST_PATH"
sudo rm -f "$DAEMON_PLIST_PATH"

# The daemon has already reset the firewall itself. Run as root from the daemon,
# executing anything in the app bundle would let an admin user, who can write to /Applications,
# gain root.
if [[ $FROMDAEMON == "n" ]]; then
    echo "Resetting firewall"
    sudo /Applications/Warren\ VPN\ Staging.app/Contents/Resources/warren-setup reset-firewall || echo "Failed to reset firewall"
    echo "Removing device from account"
    sudo /Applications/Warren\ VPN\ Staging.app/Contents/Resources/warren-setup remove-device || echo "Failed to remove device from account"
fi

echo "Removing zsh shell completion symlink ..."
sudo rm -f /usr/local/share/zsh/site-functions/_warren-staging

echo "Removing fish shell completion symlink ..."

sudo rm -f "/opt/homebrew/share/fish/vendor_completions.d/warren-staging.fish"
sudo rm -f "/usr/local/share/fish/vendor_completions.d/warren-staging.fish"

echo "Removing CLI symlinks from /usr/local/bin/ ..."
sudo rm -f /usr/local/bin/warren-staging /usr/local/bin/warren-problem-report-staging

echo "Removing app from /Applications ..."
sudo rm -rf /Applications/Warren\ VPN\ Staging.app
sudo pkgutil --forget com.warrenbrowse.vpn.staging || true

echo "Removing login item ..."
osascript -e 'tell application "System Events" to delete login item "Warren VPN Staging"' 2>/dev/null || true

[[ $ASSUMEYES == "y" ]] || read -r -p "Do you want to delete the log and cache files the app has created? (y/n) "
if [[ $ASSUMEYES == "y" || "$REPLY" =~ [Yy]$ ]]; then
    sudo rm -rf /var/log/warren-vpn-staging /var/root/Library/Caches/warren-vpn-staging /Library/Caches/warren-vpn-staging \
        /etc/warren-vpn-staging/cache
    for user in /Users/*; do
        user_log_dir="$user/Library/Logs/Warren VPN Staging"
        if [[ -d "$user_log_dir" ]]; then
            echo "Deleting GUI logs at $user_log_dir"
            sudo rm -rf "$user_log_dir"
        fi
    done
fi

# The daemon runs this script when the app is moved to the Trash, which is how a Mac user
# reinstalls it as often as how they remove it. The settings hold the wallet's recovery phrase,
# the account itself, so only an uninstall the user runs and confirms deletes them: a reinstall
# then finds the same account.
if [[ $FROMDAEMON == "y" ]]; then
    echo "Keeping the settings and the account they hold for a reinstall"
else
    echo "The settings hold this Mac's copy of the account's recovery phrase. Once they are deleted, only the phrase you wrote down restores the account."
    [[ $ASSUMEYES == "y" ]] || read -r -p "Do you want to delete the Warren VPN Staging settings? (y/n) "
    if [[ $ASSUMEYES == "y" || "$REPLY" =~ [Yy]$ ]]; then
        sudo rm -rf /etc/warren-vpn-staging
        # The phrase itself is in the System Keychain, under the daemon's signing identifier.
        sudo security delete-generic-password -s com.warrenbrowse.vpn.staging.daemon -a warren_mnemonic \
            /Library/Keychains/System.keychain > /dev/null 2>&1 || true
        for user in /Users/*; do
            user_settings_dir="$user/Library/Application Support/Warren VPN Staging"
            if [[ -d "$user_settings_dir" ]]; then
                echo "Deleting GUI settings at $user_settings_dir"
                sudo rm -rf "$user_settings_dir"
            fi
        done
    fi
fi

# When run from a non-standard directory, like when detecting that the app bundle is gone,
# we must also delete the uninstall script itself
rm -f "$0" || true
