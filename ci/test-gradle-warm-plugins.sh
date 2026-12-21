#!/usr/bin/env bash
# Tests for ci/gradle-warm-plugins.sh, against a stand-in gradlew that fails a
# set number of times and records the arguments of every call.
#
#   bash ci/test-gradle-warm-plugins.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WARM="$HERE/gradle-warm-plugins.sh"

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

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cat > "$TMP/gradlew" << 'EOF'
#!/usr/bin/env bash
calls=$(($(cat "$STATE/calls" 2> /dev/null || echo 0) + 1))
echo "$calls" > "$STATE/calls"
echo "$*" >> "$STATE/args"
[ "$calls" -gt "$FAILURES" ]
EOF
chmod +x "$TMP/gradlew"
# The pauses are recorded instead of slept.
mkdir -p "$TMP/bin"
printf '#!/usr/bin/env bash\necho "$1" >> "$STATE/sleeps"\n' > "$TMP/bin/sleep"
chmod +x "$TMP/bin/sleep"

run() { # run <failures before success>: prints the exit code
	STATE="$TMP/state-$1"
	mkdir -p "$STATE"
	STATE="$STATE" FAILURES="$1" PATH="$TMP/bin:$PATH" \
		bash "$WARM" "$TMP/gradlew" > /dev/null 2>&1
	echo $?
}
calls() { cat "$TMP/state-$1/calls" 2> /dev/null || echo 0; }
call() { sed -n "$2p" "$TMP/state-$1/args" 2> /dev/null; }
sleeps() { paste -sd ' ' "$TMP/state-$1/sleeps" 2> /dev/null; }

echo "gradle-warm-plugins.sh"
check "a first success ends it" "0 1" "$(run 0) $(calls 0)"
check "the first call configures the build and shows why it fails" "help --stacktrace" "$(call 0 1)"
check "two portal misses are retried" "0 3" "$(run 2) $(calls 2)"
check "a retry asks the repositories again instead of reusing a cached miss" \
	"help --stacktrace --refresh-dependencies" "$(call 2 2)"
check "it gives up after five attempts" "1 5" "$(run 9) $(calls 9)"
check "each pause doubles, so the retries outlast a miss of several minutes" \
	"30 60 120 240" "$(sleeps 9)"

echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
