#!/usr/bin/env bash
# The Android release keystore is the production upload key, and the secrets
# that carry it are repository-wide. A beta build that read them would sign
# with that key instead of the fallback every published beta carries, and each
# installed beta would then refuse the update (INSTALL_FAILED_UPDATE_INCOMPATIBLE,
# whose only way past erases the wallet). So release.yml's Android job may read
# those secrets for the production channel only.
#
#   bash ci/test-android-release-keystore.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKFLOW="$HERE/../.github/workflows/release.yml"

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

job="$(awk '/^  build-android:$/ { on = 1; print; next } on && /^  [a-z][a-z0-9-]*:$/ { exit } on' "$WORKFLOW")"
count() { printf '%s\n' "$job" | grep -cE "$1"; }

echo "release.yml build-android"
check "the job exists" yes "$([ -n "$job" ] && echo yes || echo no)"
for secret in ANDROID_KEYSTORE_BASE64 ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD; do
	check "$secret is read in one place" 1 "$(count "secrets\.$secret\b")"
	check "$secret is read for the production channel only" 1 \
		"$(count "needs\.tag-guard\.outputs\.channel == 'prod' && secrets\.$secret \|\| ''")"
done
check "no step signs a beta with the release keystore" 0 \
	"$(count "WARREN_CHANNEL == 'beta' && env\.ANDROID_KEYSTORE_B64 != ''")"

echo
if [ "$failures" -gt 0 ]; then
	echo "$failures of $checks checks failed"
	exit 1
fi
echo "all $checks checks passed"
