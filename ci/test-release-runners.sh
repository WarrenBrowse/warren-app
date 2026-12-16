#!/usr/bin/env bash
# Tests for the switch that moves the release legs that used to need the
# self-hosted Mac (the macOS pkg, the headless macOS bundle and the Android
# APK) onto GitHub-hosted runners (ci/release-runners.sh), and for the
# workflows reading it rather than naming the Mac's labels themselves.
#
#   bash ci/test-release-runners.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
RUNNERS="$HERE/release-runners.sh"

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
status() { "$@" > /dev/null 2>&1; echo $?; }
field() { # field <key> <requested> <configured>
	bash "$RUNNERS" "$2" "$3" 2> /dev/null | sed -n "s/^$1=//p"
}
# runs-on reads the value through fromJSON, so it must parse as JSON.
json() { python3 -I -c 'import json,sys; print(json.dumps(json.loads(sys.argv[1]), separators=(",", ":")))' "$1" 2> /dev/null || echo invalid; }

mac='["self-hosted","macOS","ARM64"]'

echo "unset, the release runs where it always ran"
check "pool" self-hosted "$(field pool "" "")"
check "the macOS legs take the Mac's labels" "$mac" "$(json "$(field macos-runner "" "")")"
check "the Android leg takes the Mac's labels" "$mac" "$(json "$(field android-runner "" "")")"

echo "the repository variable"
check "hosted moves the pool" hosted "$(field pool "" hosted)"
check "the macOS legs go to a hosted macOS runner" '"macos-26"' "$(json "$(field macos-runner "" hosted)")"
check "the Android leg goes to a hosted Linux runner" '"ubuntu-24.04"' "$(json "$(field android-runner "" hosted)")"
check "self-hosted keeps the Mac" self-hosted "$(field pool "" self-hosted)"
check "a value it does not know is refused, never read as the default" 1 "$(status bash "$RUNNERS" "" Hosted)"

echo "the dispatch input"
check "'variable' follows the repository variable" hosted "$(field pool variable hosted)"
check "'variable' with the variable unset keeps the Mac" self-hosted "$(field pool variable "")"
check "hosted overrides an unset variable" hosted "$(field pool hosted "")"
check "self-hosted overrides a hosted variable" self-hosted "$(field pool self-hosted hosted)"
check "an input it does not know is refused" 1 "$(status bash "$RUNNERS" elsewhere "")"

echo "the workflows read the switch"
# The three legs are the only ones of these two files that ever ran on the
# Mac; a label written back into either file bypasses the switch.
for wf in release.yml release-daemon.yml; do
	check "$wf names no self-hosted label itself" 0 \
		"$(grep -cE '^[[:space:]]*runs-on:.*self-hosted' "$ROOT/.github/workflows/$wf")"
done
uses() { # uses <workflow> <job output>: how many jobs run on that output
	grep -cF "runs-on: \${{ fromJSON(needs.$2) }}" "$ROOT/.github/workflows/$1"
}
check "release.yml runs the macOS pkg on the switch" 1 \
	"$(uses release.yml tag-guard.outputs.macos-runner)"
check "release.yml runs the Android APK on the switch" 1 \
	"$(uses release.yml tag-guard.outputs.android-runner)"
check "release-daemon.yml runs the macOS bundle on the switch" 1 \
	"$(uses release-daemon.yml resolve.outputs.macos-runner)"

echo "the hosted Android leg fetches Maven Central through its mirror"
# Installed into ~/.gradle/init.d, which the Mac shares with every job and
# person on it: only a hosted runner may receive it.
check "build-android installs the mirror init script on a hosted runner only" 1 \
	"$(grep -A4 'name: Fetch Maven Central through its mirror (hosted runner)' "$ROOT/.github/workflows/release.yml" \
		| grep -cF "if: env.WARREN_RELEASE_POOL == 'hosted'")"
check "the init script it installs exists" yes \
	"$([ -f "$HERE/gradle-maven-central-mirror.gradle" ] && echo yes || echo no)"
# The Plugin Portal sometimes answers nothing to a cold hosted runner; the
# plugins are resolved with retries before the build (ci/gradle-warm-plugins.sh).
check "build-android resolves the Gradle plugins with retries on a hosted runner" 1 \
	"$(grep -A4 'name: Resolve the Gradle plugins (hosted runner)' "$ROOT/.github/workflows/release.yml" \
		| grep -cF "if: env.WARREN_RELEASE_POOL == 'hosted'")"
check "it runs the warm-up script from android/" 1 \
	"$(grep -A6 'name: Resolve the Gradle plugins (hosted runner)' "$ROOT/.github/workflows/release.yml" \
		| grep -cE '^        run: bash \.\./ci/gradle-warm-plugins\.sh$')"
check "the plugins are resolved before either Android build" "warm prod beta" \
	"$(grep -oE 'name: (Resolve the Gradle plugins \(hosted runner\)|Build signed AAB \+ APK \(prod\)|Build release APK signed with the runner debug key \(beta\))' \
		"$ROOT/.github/workflows/release.yml" | sed -E 's/.*Resolve.*/warm/; s/.*\(prod\)/prod/; s/.*\(beta\)/beta/' | tr '\n' ' ' | sed 's/ $//')"

echo "the hosted Android leg signs with the key the published betas carry"
# A first hosted build put the key in ~/.android and AGP signed with another
# one (911fad28...), which the signer assertion refused: the image points AGP
# elsewhere. ANDROID_USER_HOME is the first place AGP reads, so the job sets it.
check "the fallback key is installed under an ANDROID_USER_HOME the job sets" 1 \
	"$(grep -A20 'name: Install the fallback signing key (hosted runner)' "$ROOT/.github/workflows/release.yml" \
		| grep -cF 'echo "ANDROID_USER_HOME=$user_home" >> "$GITHUB_ENV"')"

echo
echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
