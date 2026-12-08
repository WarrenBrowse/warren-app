#!/usr/bin/env bash
# Tests for ci/check-api-fallback-address.sh: the bundled API address of an
# environment passes only while public DNS still answers it, and a check that
# reached no resolver is not read as a pass.
#
#   bash ci/test-check-api-fallback-address.sh
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$here/check-api-fallback-address.sh"
# shellcheck source=SCRIPTDIR/../scripts/utils/product-env.sh
source "$here/../scripts/utils/product-env.sh"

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

dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT

# A dig stand-in: prints $dir/<resolver>.answer for "@<resolver>", and fails
# like an unreachable resolver when that file is absent.
cat > "$dir/dig" <<'STUB'
#!/usr/bin/env bash
for arg in "$@"; do
	case "$arg" in @*) resolver="${arg#@}" ;; esac
done
answer="$(dirname "$0")/$resolver.answer"
[ -f "$answer" ] || exit 9
cat "$answer"
STUB
chmod 755 "$dir/dig"
export WARREN_DIG="$dir/dig"

answer() { # answer <resolver> <lines...>
	printf '%s\n' "${@:2}" > "$dir/$1.answer"
}
silence() { rm -f "$dir/1.1.1.1.answer" "$dir/8.8.8.8.answer"; }

beta="$(warren_env_api_fallback_ipv4 beta)"

answer 1.1.1.1 "$beta"
answer 8.8.8.8 "$beta"
check "the bundled address DNS answers passes" 0 "$(status bash "$SCRIPT" beta)"

answer 1.1.1.1 beta.warrenbrowse.com. "$beta"
answer 8.8.8.8 beta.warrenbrowse.com. "$beta"
check "an answer through a CNAME passes" 0 "$(status bash "$SCRIPT" beta)"

answer 1.1.1.1 192.0.2.10
answer 8.8.8.8 192.0.2.10
check "an address DNS no longer answers is refused" 1 "$(status bash "$SCRIPT" beta)"
out="$(bash "$SCRIPT" beta 2>&1)"
check "the refusal names the bundled and the answered address" yes \
	"$(case "$out" in *"$beta"*192.0.2.10*|*192.0.2.10*"$beta"*) echo yes ;; *) echo no ;; esac)"

answer 1.1.1.1 "$beta"
answer 8.8.8.8 192.0.2.10
check "one resolver disagreeing is enough to refuse" 1 "$(status bash "$SCRIPT" beta)"

silence
answer 8.8.8.8 "$beta"
check "one unreachable resolver does not fail the check" 0 "$(status bash "$SCRIPT" beta)"

silence
check "no resolver answering is not a pass" 2 "$(status bash "$SCRIPT" beta)"

answer 1.1.1.1 ""
answer 8.8.8.8 ""
check "an empty answer is not a pass" 2 "$(status bash "$SCRIPT" beta)"

answer 1.1.1.1 "$beta"
answer 8.8.8.8 "$beta"
check "a stale environment fails the whole run" 1 "$(status bash "$SCRIPT" beta prod)"

check "an unknown environment is a usage error" 2 "$(status bash "$SCRIPT" nightly)"

printf '%d checks, %d failed\n' "$checks" "$failures"
[ "$failures" -eq 0 ]
