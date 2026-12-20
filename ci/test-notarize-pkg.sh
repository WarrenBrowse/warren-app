#!/usr/bin/env bash
# ci/notarize-pkg.sh against a stand-in xcrun that plays Apple's notary
# service from a script. A new team's submissions can sit "In Progress" for
# hours, held for additional analysis, and one network blip killed a
# `notarytool submit --wait` two and a half hours in, which build-with-retry
# then took for a build failure and answered with a full rebuild (release dry
# run 49719437616).
#
#   bash ci/test-notarize-pkg.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
SCRIPT="$HERE/notarize-pkg.sh"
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

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir "$TMP/bin"
ID=0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0
# The stand-in reads its scenario from $FAKE: submit_failures and
# staple_failures count down, and each info call takes the next line of
# statuses (the last one repeats). ERR is a call that fails on the network.
cat > "$TMP/bin/xcrun" << EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "\$FAKE/calls"
countdown() {
	n=\$(cat "\$FAKE/\$1" 2> /dev/null || echo 0)
	[ "\$n" -gt 0 ] || return 1
	echo \$((n - 1)) > "\$FAKE/\$1"
}
case "\$1 \$2" in
"notarytool submit")
	if countdown submit_failures; then
		echo 'Error: HTTPError(statusCode: nil, error: The Internet connection appears to be offline.)' >&2
		exit 1
	fi
	printf '{"id":"$ID","message":"Successfully uploaded file","path":"%s"}\n' "\$3"
	;;
"notarytool info")
	status=\$(head -1 "\$FAKE/statuses")
	[ "\$(wc -l < "\$FAKE/statuses")" -gt 1 ] && sed -i.bak 1d "\$FAKE/statuses"
	if [ "\$status" = ERR ]; then
		echo 'Error: HTTPError(statusCode: nil, error: The Internet connection appears to be offline.)' >&2
		exit 1
	fi
	printf '{"createdDate":"2026-12-16T05:20:42.693Z","id":"%s","name":"x.pkg","status":"%s"}\n' "\$3" "\$status"
	;;
"notarytool log")
	echo "the notary log of \$3"
	;;
"stapler staple")
	if countdown staple_failures; then
		echo 'CloudKit query failed' >&2
		exit 65
	fi
	;;
"stapler validate") ;;
*) exit 99 ;;
esac
EOF
chmod +x "$TMP/bin/xcrun"

touch "$TMP/WarrenVPN-1.2.3.pkg" "$TMP/Other-1.2.3.pkg"
PKG="$TMP/WarrenVPN-1.2.3.pkg"

# scenario <name> <statuses, one per line> [submit_failures] [staple_failures]
scenario() {
	FAKE="$TMP/$1"
	mkdir "$FAKE"
	printf '%s\n' "$2" > "$FAKE/statuses"
	echo "${3:-0}" > "$FAKE/submit_failures"
	echo "${4:-0}" > "$FAKE/staple_failures"
	: > "$FAKE/calls"
}
# run <args...>: the script with the API key credentials and no pauses.
run() {
	env FAKE="$FAKE" PATH="$TMP/bin:$PATH" \
		APPSTORECONNECT_API_KEY_PATH=/run/key.p8 APPSTORECONNECT_API_KEY_ID=KEYID \
		APPSTORECONNECT_API_ISSUER_ID=ISSUER \
		WARREN_NOTARY_POLL_SECONDS=0 WARREN_NOTARY_RETRY_SECONDS=0 \
		${EXTRA_ENV[@]+"${EXTRA_ENV[@]}"} bash "$SCRIPT" "$@" > "$FAKE/out" 2>&1
	echo $?
}
calls() { grep -c "^$1" "$FAKE/calls"; }
EXTRA_ENV=()

echo "Accepted after a wait and a network error"
scenario accepted "$(printf 'In Progress\nERR\nIn Progress\nAccepted')"
check "it succeeds" 0 "$(run "$PKG")"
check "it submits once" 1 "$(calls 'notarytool submit')"
check "it submits that pkg with the helper's credentials, without waiting on the upload call" yes \
	"$(grep -qxF "notarytool submit $PKG --key /run/key.p8 --key-id KEYID --issuer ISSUER --output-format json" "$FAKE/calls" && echo yes || echo no)"
check "it asks for the verdict until Apple gives one" 4 "$(calls "notarytool info $ID")"
check "it staples the pkg" 1 "$(grep -cxF "stapler staple $PKG" "$FAKE/calls")"
check "it checks the stapled ticket" 1 "$(grep -cxF "stapler validate $PKG" "$FAKE/calls")"
check "it names the submission in the log" yes \
	"$(grep -q "$ID" "$FAKE/out" && echo yes || echo no)"

echo "an upload that fails twice"
scenario upload-retry Accepted 2
check "it succeeds" 0 "$(run "$PKG")"
check "it submits three times" 3 "$(calls 'notarytool submit')"

echo "an upload that never goes through"
scenario upload-dead Accepted 3
check "it fails" 1 "$(run "$PKG")"
check "after three attempts" 3 "$(calls 'notarytool submit')"
check "and asks for no verdict" 0 "$(calls 'notarytool info')"

# A verdict is read on the first answer, so a zero deadline tells a script
# that took it for "In Progress" apart, instead of looping forever.
EXTRA_ENV=(WARREN_NOTARY_DEADLINE_MINUTES=0)
for verdict in Invalid Rejected; do
	echo "$verdict"
	scenario "$verdict" "$verdict"
	check "it fails" 1 "$(run "$PKG")"
	check "the error gives Apple's verdict" yes \
		"$(grep '^::error' "$FAKE/out" | grep -q "answered $verdict" && echo yes || echo no)"
	check "it prints Apple's log of the submission" 1 "$(calls "notarytool log $ID")"
	check "it staples nothing" 0 "$(calls 'stapler')"
done

echo "a status it does not know"
scenario unknown Teleported
check "it fails" 1 "$(run "$PKG")"
check "the error names that status" yes \
	"$(grep '^::error' "$FAKE/out" | grep -q 'Teleported' && echo yes || echo no)"
check "it staples nothing" 0 "$(calls 'stapler')"
EXTRA_ENV=()

echo "no verdict before the deadline"
scenario deadline 'In Progress'
EXTRA_ENV=(WARREN_NOTARY_DEADLINE_MINUTES=0)
check "it fails" 1 "$(run "$PKG")"
EXTRA_ENV=()
check "it staples nothing" 0 "$(calls 'stapler')"
check "the error names the submission still running at Apple" yes \
	"$(grep '^::error' "$FAKE/out" | grep -q "$ID" && echo yes || echo no)"

echo "a ticket the stapler fails to fetch once"
scenario staple-retry Accepted 0 1
check "it succeeds" 0 "$(run "$PKG")"
check "it staples twice" 2 "$(calls 'stapler staple')"

echo "a ticket the stapler never fetches"
scenario staple-dead Accepted 0 3
check "it fails" 1 "$(run "$PKG")"
check "after three attempts" 3 "$(calls 'stapler staple')"

echo "a zip of bare binaries"
touch "$TMP/warren-binaries.zip"
scenario zip "$(printf 'In Progress\nAccepted')"
check "it succeeds" 0 "$(run "$TMP/warren-binaries.zip")"
check "it submits the zip" 1 "$(grep -c "^notarytool submit $TMP/warren-binaries.zip " "$FAKE/calls")"
# Apple staples no ticket to a zip nor to a bare binary: Gatekeeper fetches it
# online by the binary's code hash.
check "it staples nothing" 0 "$(calls 'stapler')"

echo "what it is handed"
touch "$TMP/warren-binaries.tar.gz"
scenario other-format Accepted
check "a file the notary service does not take is refused" 1 "$(run "$TMP/warren-binaries.tar.gz")"
check "before any upload" 0 "$(calls 'notarytool')"
scenario two-pkgs Accepted
check "two pkgs are refused" 1 "$(run "$PKG" "$TMP/Other-1.2.3.pkg")"
check "before any upload" 0 "$(calls 'notarytool')"
scenario no-pkg Accepted
check "a pattern that matched nothing is refused" 1 "$(run "$TMP/dist/*.pkg")"
check "before any upload" 0 "$(calls 'notarytool')"
scenario no-credential Accepted
check "no credential is refused" 1 \
	"$(env -i FAKE="$FAKE" PATH="$TMP/bin:$PATH" HOME="$HOME" bash "$SCRIPT" "$PKG" > /dev/null 2>&1; echo $?)"
check "before any upload" 0 "$(calls 'notarytool')"

echo "release.yml build-macos"
JOB="$(sed -n '/^  build-macos:/,/^  build-linux:/p' "$WORKFLOW")"
check "no build step notarizes inside the build retry" 0 \
	"$(printf '%s\n' "$JOB" | grep -c -- '--notarize')"
# step <name>: the two lines under that step's name.
step() { printf '%s\n' "$JOB" | grep -A2 -xF "      - name: $1" | tail -2 | sed 's/^ *//' | paste -sd' ' -; }
check "the prod pkg is notarized when the build is signed" \
	"if: env.WARREN_CHANNEL == 'prod' && env.WARREN_CSC_LINK_MACOS != '' run: bash ci/notarize-pkg.sh dist/*.pkg" \
	"$(step 'Notarize and staple the pkg')"
check "the beta pkg is notarized when the build is signed" \
	"if: env.WARREN_CHANNEL == 'beta' && env.WARREN_CSC_LINK_MACOS != '' run: bash ci/notarize-pkg.sh dist/*.pkg" \
	"$(step 'Notarize and staple the beta pkg')"
check "each notarization follows its build and precedes its staging" \
	"Build (signed)|Build (unsigned, signing assets missing)|Notarize and staple the pkg|Stage release assets (harmonized names)|Build beta (signed)|Build beta (unsigned, signing assets missing)|Notarize and staple the beta pkg|Stage beta release assets" \
	"$(printf '%s\n' "$JOB" | grep -E '^      - name: (Build|Notarize|Stage)' | sed 's/^      - name: //' | paste -sd'|' -)"

echo "build.sh --notarize"
# shellcheck disable=SC2016 # the literal text build.sh carries
check "it notarizes through the same script" 1 \
	"$(grep -cE '^[[:space:]]*bash ci/notarize-pkg\.sh dist/\*"\$PRODUCT_VERSION"\*\.pkg$' "$ROOT/build.sh")"
check "it waits on no notarytool call of its own" 0 "$(grep -c 'notarytool submit' "$ROOT/build.sh")"

echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
