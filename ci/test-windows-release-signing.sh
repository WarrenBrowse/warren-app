#!/usr/bin/env bash
# The Windows release is signed with the Certum certificate held in
# SimplySign: release.yml hands the account, its TOTP seed and the
# certificate's thumbprint to the production build alone, and
# ci/codemagic/windows-release.sh opens the certificate with them before
# build.sh signs by that thumbprint. The Azure Trusted Signing wiring it
# replaces is gone from the workflow, the script and build.sh.
#
#   bash ci/test-windows-release-signing.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
WORKFLOW="$ROOT/.github/workflows/release.yml"
SCRIPT="$HERE/codemagic/windows-release.sh"
LOGIN="$HERE/codemagic/simplysign-login.ps1"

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

job="$(awk '/^  build-windows:$/ { on = 1; print; next } on && /^  [a-z][a-z0-9-]*:$/ { exit } on' "$WORKFLOW")"
count() { printf '%s\n' "$job" | grep -cE "$1"; }

echo "release.yml build-windows"
for secret in SIMPLYSIGN_USER SIMPLYSIGN_TOTP_SECRET SIMPLYSIGN_CERT_SHA1; do
	check "$secret reaches the production build only" 1 \
		"$(count "^      $secret: \\\$\{\{ needs\.tag-guard\.outputs\.channel == 'prod' && secrets\.$secret \|\| '' \}\}$")"
done
check "no Azure Trusted Signing name is left in release.yml" 0 \
	"$(grep -cE 'AZURE_|TRUSTED_SIGNING_' "$WORKFLOW")"

echo "windows-release.sh"
check "no Azure Trusted Signing name is left" 0 "$(grep -cE 'AZURE_|TRUSTED_SIGNING_' "$SCRIPT")"
check "it opens the certificate through SimplySign" 1 \
	"$(grep -cF 'ci/codemagic/simplysign-login.ps1' "$SCRIPT")"
check "build.sh signs by the certificate's thumbprint" 1 \
	"$(grep -cE 'CERT_HASH="\$SIMPLYSIGN_CERT_SHA1"' "$SCRIPT")"
check "build.sh keeps no Azure Trusted Signing backend" 0 \
	"$(grep -cE 'WARREN_TS_|trusted-signing|AZURE_' "$ROOT/build.sh")"

echo "simplysign-login.ps1"
if command -v pwsh > /dev/null 2>&1; then
	parse="$(pwsh -NoProfile -NonInteractive -Command \
		"\$e = \$null; [void][System.Management.Automation.Language.Parser]::ParseFile('$LOGIN', [ref]\$null, [ref]\$e); \$e.Count" 2>&1 | tr -d '\r')"
	check "it parses" 0 "$parse"
	missing="$(env -u SIMPLYSIGN_USER -u SIMPLYSIGN_TOTP_SECRET -u SIMPLYSIGN_CERT_SHA1 \
		pwsh -NoProfile -NonInteractive -File "$LOGIN" 2>&1)"
	check "it stops before installing anything when the account is not set" yes \
		"$(case "$missing" in *"SIMPLYSIGN_USER is not set"*) echo yes ;; *) echo no ;; esac)"
else
	check "pwsh is available to parse it" yes no
fi

echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
