#!/usr/bin/env bash
# Tests for the one-time code the release job types into SimplySign Desktop
# (ci/codemagic/simplysign-totp.ps1). Certum's authenticator is RFC 6238 with
# HMAC-SHA256, 6 digits and a 30 s step; the reference values are RFC 6238
# appendix B's SHA-256 column, whose 8-digit codes end in the 6-digit ones.
#
#   bash ci/test-simplysign-totp.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TOTP="$HERE/codemagic/simplysign-totp.ps1"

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
code() { # code <base32 seed> <unix time>
	pwsh -NoProfile -NonInteractive -Command \
		". '$TOTP'; Get-SimplySignTotp -Secret \$env:SEED -UnixTime $2" 2> /dev/null <<< "" \
		| tr -d '\r'
}
status() { "$@" > /dev/null 2>&1; echo $?; }

# The ASCII seed "12345678901234567890123456789012", in Base32.
rfc=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA
export SEED="$rfc"

echo "RFC 6238 SHA-256 vectors"
check "T=59" 119246 "$(code "$rfc" 59)"
check "T=1111111109" 084774 "$(code "$rfc" 1111111109)"
check "T=1111111111" 062674 "$(code "$rfc" 1111111111)"
check "T=1234567890" 819424 "$(code "$rfc" 1234567890)"
check "T=2000000000" 698825 "$(code "$rfc" 2000000000)"
check "T=20000000000" 737706 "$(code "$rfc" 20000000000)"
check "the code holds for the whole 30 s step" "$(code "$rfc" 1111111110)" "$(code "$rfc" 1111111119)"

echo "the seed as Certum's QR code spells it"
SEED="$(printf '%s' "$rfc" | tr 'A-Z' 'a-z')"
check "lower case" 119246 "$(code "$SEED" 59)"
SEED="GEZD GNBV GY3T QOJQ GEZD GNBV GY3T QOJQ GEZD GNBV GY3T QOJQ GEZA===="
check "grouped and padded" 119246 "$(code "$SEED" 59)"

echo "refusals"
SEED="GEZD1NBV"
check "a character outside Base32 is refused" 1 \
	"$(status pwsh -NoProfile -NonInteractive -Command ". '$TOTP'; try { Get-SimplySignTotp -Secret \$env:SEED -UnixTime 59; exit 0 } catch { exit 1 }")"
SEED=""
check "an empty seed is refused" 1 \
	"$(status pwsh -NoProfile -NonInteractive -Command ". '$TOTP'; try { Get-SimplySignTotp -Secret \$env:SEED -UnixTime 59; exit 0 } catch { exit 1 }")"
SEED="GEZD1NBV"
out="$(pwsh -NoProfile -NonInteractive -Command ". '$TOTP'; try { Get-SimplySignTotp -Secret \$env:SEED -UnixTime 59 } catch { \$_.Exception.Message }" 2>&1)"
check "a refusal does not repeat the seed" no \
	"$(case "$out" in *GEZD*) echo yes ;; *) echo no ;; esac)"

# Certum refuses a second code from a 30 s step whose code it already refused,
# and checks a code some seconds after it is sent, and repeated refusals can
# lock the account. So the login sends each code from a step no earlier
# attempt used, with at least 20 s of it left: Get-SimplySignWait says how
# long to wait for such a step (0: now is fine).
wait_for() { # wait_for <unix time> <last step used>
	pwsh -NoProfile -NonInteractive -Command \
		". '$TOTP'; Get-SimplySignWait -UnixTime $1 -LastStep $2" 2> /dev/null <<< "" | tr -d '\r'
}
echo "choosing the step of a code"
check "a fresh step with 30 s left is used at once" 0 "$(wait_for 60 -1)"
check "a fresh step with 20 s left is used at once" 0 "$(wait_for 70 -1)"
check "a step with 15 s left waits for the next one" 15 "$(wait_for 75 -1)"
check "the step an earlier attempt used waits for the next one" 29 "$(wait_for 61 2)"
check "a step after the one used is used at once" 0 "$(wait_for 61 1)"

echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
