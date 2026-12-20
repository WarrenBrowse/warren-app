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
# build.sh calls a bare `signtool`, which the hosted runner keeps off PATH
# (release dry run 49689600751). SimplySign's smart card driver is x64.
check "it puts the Windows SDK's signtool on PATH before build.sh signs" 1 \
	"$(grep -cE '^ +PATH="\$\(windows_signtool_dir "/c/Program Files \(x86\)/Windows Kits/10/bin"\)":"\$PATH"$' "$SCRIPT")"

SIGNTOOL="$HERE/codemagic/windows-signtool.sh"
echo "windows-signtool.sh"
kits="$(mktemp -d)"
trap 'rm -rf "$kits"' EXIT
for version in 10.0.9200.0 10.0.22621.0 10.0.26100.0; do
	for arch in x86 x64 arm64; do
		mkdir -p "$kits/sdk/$version/$arch"
		: > "$kits/sdk/$version/$arch/signtool.exe"
	done
done
mkdir -p "$kits/sdk/10.0.27000.0/x64" "$kits/empty"
# shellcheck source=ci/codemagic/windows-signtool.sh
check "it picks the x64 signtool of the newest SDK that ships one" "$kits/sdk/10.0.26100.0/x64" \
	"$( (. "$SIGNTOOL" && windows_signtool_dir "$kits/sdk") 2> /dev/null)"
# shellcheck source=ci/codemagic/windows-signtool.sh
check "it fails when no SDK ships signtool" failed \
	"$( (. "$SIGNTOOL" && windows_signtool_dir "$kits/empty") > /dev/null 2>&1 && echo found || echo failed)"

echo "simplysign-login.ps1"
# SimplySign Desktop's own unattended login: a refused code closes the app, an
# accepted one registers the certificates (its decisions are tested in
# ci/test-simplysign-session.sh). Typing into its login window sent codes for
# nothing on two runs.
check "it signs in with SimplySign's own /autologin" 1 \
	"$(grep -cF "'/autologin'" "$LOGIN")"
check "it never types into a window" 0 "$(grep -cE 'SendKeys|SetForegroundWindow' "$LOGIN")"
check "it decides from the session verdict" 2 \
	"$(grep -cF 'Get-SimplySignVerdict -Thumbprint $thumbprint -AppExited' "$LOGIN")"
check "it sends a second code only after a refusal" 1 \
	"$(grep -cF "if (\$verdict -ne 'refused')" "$LOGIN")"
check "it takes every code from a step no attempt used" 1 \
	"$(grep -cE 'Get-SimplySignWait -UnixTime .* -LastStep \$lastStep' "$LOGIN")"
check "it shows SimplySign's own log, redacted, when it fails" 2 \
	"$(grep -cE '^        Show-SimplySignLog$' "$LOGIN")"
check "SimplySign logins of release runs never overlap" 1 \
	"$(count "^      group: \\\$\{\{ needs\.tag-guard\.outputs\.channel == 'prod' && 'simplysign-login'")"

# The app, the headless bundle, the siblings' releases and the check all sign
# in to the one Certum account. A concurrency group holds one pending job by
# default and cancels it when a third arrives, so each login queues instead.
echo "every SimplySign login waits its turn"
for workflow in release.yml release-daemon.yml sign-release.yml simplysign-check.yml; do
	file="$ROOT/.github/workflows/$workflow"
	logins="$(grep -cE "^      group: (simplysign-login|.*'simplysign-login')" "$file" 2> /dev/null)"
	check "$workflow takes the login group" yes "$([ "${logins:-0}" -ge 1 ] && echo yes || echo no)"
	check "$workflow queues every login it takes" "$logins" \
		"$(grep -A2 -E "^      group: (simplysign-login|.*'simplysign-login')" "$file" 2> /dev/null | grep -cE '^      queue: max$')"
	# This repository's paths outgrow MAX_PATH: a Windows checkout without
	# long paths fails before the job does anything.
	check "$workflow allows long paths on each Windows runner" \
		"$(grep -cE '^    runs-on: windows-' "$file")" "$(grep -cE 'git config --system core\.longpaths true$' "$file")"
done

# A dispatch-only workflow proves the login and one real signature in minutes,
# without a whole release run behind it.
CHECK="$ROOT/.github/workflows/simplysign-check.yml"
echo "simplysign-check.yml"
check "it exists" yes "$([ -f "$CHECK" ] && echo yes || echo no)"
check "it only runs when dispatched" "workflow_dispatch:" \
	"$(awk '/^on:/ { on = 1; next } on && /^[a-z]/ { exit } on && /^  [a-z_]+:/ { print $1 }' "$CHECK" 2> /dev/null | tr '\n' ' ' | sed 's/ $//')"
check "it signs in with the release login" 1 \
	"$(grep -cE '^        run: pwsh .*-File ci/codemagic/simplysign-login\.ps1$' "$CHECK" 2> /dev/null)"
check "it verifies the signature it made" 1 "$(grep -cE 'signtool(\.exe)?"? verify /pa' "$CHECK" 2> /dev/null)"
check "it allows long paths before its checkout, as the release job does" "core.longpaths actions/checkout" \
	"$(grep -oE 'core\.longpaths|actions/checkout' "$CHECK" 2> /dev/null | head -2 | tr '\n' ' ' | sed 's/ $//')"
check "its login never overlaps a release one" 1 "$(grep -cE "^      group: simplysign-login$" "$CHECK" 2> /dev/null)"

# The probe shows what SimplySign Desktop puts on the screen without sending a
# code: a code Certum refuses counts toward locking the account.
PROBE="$HERE/codemagic/simplysign-probe.ps1"
echo "simplysign-probe.ps1"
check "it exists" yes "$([ -f "$PROBE" ] && echo yes || echo no)"
check "it never reads the one-time code seed" 0 "$(grep -c 'SIMPLYSIGN_TOTP_SECRET' "$PROBE" 2> /dev/null || true)"
check "the check workflow runs it when asked" 1 \
	"$(grep -cE '^        run: pwsh .*-File ci/codemagic/simplysign-probe\.ps1( |$)' "$CHECK" 2> /dev/null)"
check "the check workflow hands the seed to the login step alone" 1 \
	"$(grep -c 'secrets.SIMPLYSIGN_TOTP_SECRET' "$CHECK" 2> /dev/null)"
check "the login step is the one that receives it" 1 \
	"$(awk '/- name: Sign in to SimplySign/ { on = 1 } on && /- name:/ && !/Sign in to SimplySign/ { on = 0 } on' "$CHECK" 2> /dev/null | grep -c 'secrets.SIMPLYSIGN_TOTP_SECRET')"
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
