#!/usr/bin/env bash
# Tests for the decisions of the SimplySign login (ci/codemagic/simplysign-session.ps1).
#
# SimplySign Desktop 9.4.4.92, decompiled: a refused /autologin posts WM_CLOSE
# to itself and the process ends; an accepted one keeps running and registers
# every certificate of the account's cards in Cert:\CurrentUser\My. So the
# login can tell a refused code from a certificate that never came, and must
# not spend another code on an accepted login: a second /autologin closes the
# running session first.
#
#   bash ci/test-simplysign-session.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SESSION="$HERE/codemagic/simplysign-session.ps1"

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
ps() {
	pwsh -NoProfile -NonInteractive -Command ". '$SESSION'; $1" 2> /dev/null <<< "" | tr -d '\r'
}

WANTED=C6E024621C7530533707B84BD8631568964F2840
OTHER=40F9C8BA2E2D71F7F2CDC1046BA5A002E95CEAFC
RUNNER=1111111111111111111111111111111111111111
certum() { # certum <thumbprint>: a store entry issued by Certum
	echo "[pscustomobject]@{ Thumbprint = '$1'; Issuer = 'CN=Certum Code Signing 2021 CA, O=Asseco Data Systems S.A., C=PL'; HasPrivateKey = \$true }"
}
runner() {
	echo "[pscustomobject]@{ Thumbprint = '$RUNNER'; Issuer = 'CN=Some Runner CA'; HasPrivateKey = \$true }"
}
verdict() { # verdict <app exited: $true|$false> <store entries, comma separated>
	ps "Get-SimplySignVerdict -Thumbprint '$WANTED' -AppExited $1 -Store @($2)"
}

echo "the outcome of one /autologin"
check "the wanted certificate with its key is open" open \
	"$(verdict '$false' "$(certum "$WANTED"), $(runner)")"
check "a Certum certificate under another thumbprint is a configuration error" wrong-certificate \
	"$(verdict '$false' "$(certum "$OTHER"), $(runner)")"
check "an exited app with no certificate was refused" refused \
	"$(verdict '$true' "$(runner)")"
check "a running app with no certificate yet is still waiting" waiting \
	"$(verdict '$false' "$(runner)")"
check "the wanted certificate without its key is still waiting" waiting \
	"$(verdict '$false' "[pscustomobject]@{ Thumbprint = '$WANTED'; Issuer = 'CN=Certum'; HasPrivateKey = \$false }")"
check "the thumbprint is compared whatever its case" open \
	"$(ps "Get-SimplySignVerdict -Thumbprint '$(echo "$WANTED" | tr 'A-F' 'a-f')' -AppExited \$false -Store @($(certum "$WANTED"))")"

echo "SimplySign's own log, shown on failure"
log_lines=(
	"2026-12-16 00:44:02 logging in. user: support@warrenbrowse.com ..."
	"... login ok. token valid for 900 secs"
	"SCSCORE->listCertificates(1234567890123) ..."
	"62311d177ae6b923695eb8b5a39377c1 sn:62311D177AE6B923695EB8B5A39377C1 status:active"
	"... login failed(400). error: {\"error\":\"invalid_grant\",\"access\":\"eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ4In0.c2lnbmF0dXJl\"}"
	"pipe name: SimplySign-c49b9c71-5a5a-4a96-8fcd-b8d146b9f198"
)
printf '%s\n' "${log_lines[@]}" > "${TMPDIR:-/tmp}/simplysign-test-log.txt"
shown="$(ps "Get-Content '${TMPDIR:-/tmp}/simplysign-test-log.txt' | Format-SimplySignLog")"
check "the login never appears" no "$(case "$shown" in *warrenbrowse*) echo yes ;; *) echo no ;; esac)"
check "card numbers are blanked" no "$(case "$shown" in *1234567890123*) echo yes ;; *) echo no ;; esac)"
check "serials and fingerprints are blanked" no "$(case "$shown" in *62311*) echo yes ;; *) echo no ;; esac)"
check "tokens are blanked" no "$(case "$shown" in *eyJhbGci*) echo yes ;; *) echo no ;; esac)"
check "the outcome of the login stays readable" yes "$(case "$shown" in *"login ok"*) echo yes ;; *) echo no ;; esac)"
check "the server's refusal stays readable" yes "$(case "$shown" in *invalid_grant*) echo yes ;; *) echo no ;; esac)"
check "lines that say nothing about the login are left out" no "$(case "$shown" in *"pipe name"*) echo yes ;; *) echo no ;; esac)"
rm -f "${TMPDIR:-/tmp}/simplysign-test-log.txt"

echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
