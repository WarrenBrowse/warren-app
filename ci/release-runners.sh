#!/usr/bin/env bash
# Picks the runners of the three release legs that used to run only on the
# self-hosted Mac: the macOS pkg (release.yml build-macos), the headless macOS
# bundle (release-daemon.yml macos) and the Android APK (release.yml
# build-android). Prints KEY=VALUE lines for $GITHUB_OUTPUT.
#
#   bash ci/release-runners.sh <requested> <configured>
#
#   requested   the workflow_dispatch input: '' or 'variable' (use the
#               configured value), 'hosted' or 'self-hosted'. A tag push
#               carries no input, so it always reads the configured value.
#   configured  the repository variable WARREN_RELEASE_RUNNERS: unset or
#               'self-hosted' keeps the Mac, 'hosted' moves the three legs to
#               GitHub-hosted runners.
#
# Why the switch exists: the Mac is shared, and its memory guard kills the
# largest process once compressed memory passes its threshold, which is the
# fat-LTO rustc of warren-daemon or the Android Gradle daemon during a
# release (beta-v1.1.62 and beta-v1.1.64 lost those three legs that way).
# A value this script does not know fails the release instead of falling
# back to either pool: a typo must never decide where a release builds.
set -euo pipefail

requested="${1:-}"
configured="${2:-}"

case "$requested" in
'' | variable) choice="$configured" ;;
hosted | self-hosted) choice="$requested" ;;
*)
	echo "::error::release runners input '$requested' is not one of variable, hosted, self-hosted" >&2
	exit 1
	;;
esac

case "$choice" in
'' | self-hosted)
	pool=self-hosted
	macos='["self-hosted","macOS","ARM64"]'
	android='["self-hosted","macOS","ARM64"]'
	;;
hosted)
	pool=hosted
	# Apple silicon, 3 vCPU and 7 GB, free for a public repository; the image
	# carries Xcode, which pkgbuild, codesign and notarytool come from.
	macos='"macos-26"'
	# 4 vCPU and 16 GB, the Android SDK on the image; the NDK the build pins
	# is installed by the Android Gradle plugin when the image lacks it.
	android='"ubuntu-24.04"'
	;;
*)
	echo "::error::repository variable WARREN_RELEASE_RUNNERS='$choice' is not one of hosted, self-hosted (or unset)" >&2
	exit 1
	;;
esac

echo "pool=$pool"
echo "macos-runner=$macos"
echo "android-runner=$android"
