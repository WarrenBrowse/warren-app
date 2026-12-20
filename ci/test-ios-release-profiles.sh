#!/usr/bin/env bash
# A signed iOS archive takes each target's provisioning profile from the line
# release.yml appends to that target's generated xcconfig. A profile named on
# the target itself in project.pbxproj outranks that line: Mullvad's
# "Mullvad VPN Release" did, and the first signed archive stopped on it
# (release dry run 49689600751). This asks Xcode which profile each target
# resolves, on a copy of the project.
#
#   bash ci/test-ios-release-profiles.sh    (macOS with Xcode and the iOS SDK)
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
WORKFLOW="$ROOT/.github/workflows/release.yml"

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

echo "release.yml build-ios"
for target in App PacketTunnel; do
	role=APP
	[ "$target" = PacketTunnel ] && role=TUNNEL
	check "it names the $target profile in $target.xcconfig" 1 \
		"$(grep -cF "printf 'PROVISIONING_PROFILE_SPECIFIER[config=Release] = %s\\n' \"\$IOS_${role}_PROFILE_NAME\" >> $target.xcconfig" "$WORKFLOW")"
done

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cp -R "$ROOT/ios/WarrenVPN.xcodeproj" "$ROOT/ios/Configurations" "$TMP/"
for template in "$TMP"/Configurations/*.xcconfig.template; do
	cp "$template" "${template%.template}"
done
printf 'PROVISIONING_PROFILE_SPECIFIER[config=Release] = %s\n' "Test App Store App" >> "$TMP/Configurations/App.xcconfig"
printf 'PROVISIONING_PROFILE_SPECIFIER[config=Release] = %s\n' "Test App Store Tunnel" >> "$TMP/Configurations/PacketTunnel.xcconfig"

resolved() { # resolved <target> <setting> [<NAME=value> passed to xcodebuild...]
	local target="$1" key="$2"
	shift 2
	xcodebuild -showBuildSettings -project "$TMP/WarrenVPN.xcodeproj" -target "$target" \
		-configuration Release -sdk iphoneos "$@" 2> /dev/null |
		awk -v key="$key" '$1 == key && $2 == "=" { sub(/^[^=]*= /, ""); print; exit }'
}

echo "project.pbxproj, Release for devices"
check "the app takes the profile its xcconfig names" "Test App Store App" \
	"$(resolved WarrenVPN PROVISIONING_PROFILE_SPECIFIER)"
check "the tunnel takes the profile its xcconfig names" "Test App Store Tunnel" \
	"$(resolved PacketTunnel PROVISIONING_PROFILE_SPECIFIER)"
check "the app signs with the Apple Distribution certificate release.yml installs" "Apple Distribution" \
	"$(resolved WarrenVPN CODE_SIGN_IDENTITY)"
check "the tunnel signs with the Apple Distribution certificate release.yml installs" "Apple Distribution" \
	"$(resolved PacketTunnel CODE_SIGN_IDENTITY)"
check "no Mullvad profile name is left in the project" 0 \
	"$(grep -c 'Mullvad VPN Release' "$ROOT/ios/WarrenVPN.xcodeproj/project.pbxproj")"

# App Store Connect refuses a second upload under a build number it has seen,
# and Version.xcconfig holds 1 for every build. The release version is the
# build number instead: tag-guard only lets a strictly higher tag through.
echo "build number"
# The job ends at the next job of the workflow, whichever it is: submit-ios
# follows it and names the same version.
IOS_JOB="$(sed -n '/^  build-ios:/,/^  [a-z][a-z0-9-]*:$/p' "$WORKFLOW")"
# shellcheck disable=SC2016 # the workflow's own text
check "build-ios reads the release version" 1 \
	"$(printf '%s\n' "$IOS_JOB" | grep -cxF '      WARREN_VERSION: ${{ needs.tag-guard.outputs.version }}')"
# shellcheck disable=SC2016,SC1003 # the workflow's own text, its line ending in a backslash
check "the archive takes it as the build number" 1 \
	"$(printf '%s\n' "$IOS_JOB" | grep -cxF '            CURRENT_PROJECT_VERSION="$WARREN_VERSION" \')"
for target in WarrenVPN PacketTunnel; do
	check "$target takes a build number given on the command line" 1.1.72 \
		"$(resolved "$target" CURRENT_PROJECT_VERSION CURRENT_PROJECT_VERSION=1.1.72)"
done
for plist in "WarrenVPN/Supporting Files/Info.plist" "PacketTunnel/Info.plist"; do
	# shellcheck disable=SC2016 # the plist's own text
	check "$plist takes its build number from the build settings" 1 \
		"$(grep -A1 '<key>CFBundleVersion</key>' "$ROOT/ios/$plist" | grep -cF '<string>$(CURRENT_PROJECT_VERSION)</string>')"
done

echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
