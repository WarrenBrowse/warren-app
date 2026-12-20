#!/usr/bin/env bash
# Notarizes one signed pkg and staples its ticket, or one zip of signed
# binaries, whose ticket nothing can carry: Apple staples no ticket to a zip
# nor to a bare binary, and Gatekeeper fetches it online by the code hash.
#
#   bash ci/notarize-pkg.sh dist/*.pkg
#   bash ci/notarize-pkg.sh warren-binaries.zip
#
# It asks for the verdict itself rather than through `notarytool submit
# --wait`, whose single connection one network blip ends: a new team's
# submissions can be held hours for "additional analysis", and a failed wait
# inside build-with-retry.sh used to restart the whole build. A call that
# fails on the network is retried; only Apple's verdict or the deadline ends
# the wait, and the error then names the submission, which keeps running at
# Apple.
#
#   WARREN_NOTARY_DEADLINE_MINUTES  how long to wait for a verdict (60)
#   WARREN_NOTARY_POLL_SECONDS      between two status requests (30)
#   WARREN_NOTARY_RETRY_SECONDS     between two upload or staple attempts (20)
#
# Credentials: scripts/utils/notarytool-auth.sh.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
deadline_minutes="${WARREN_NOTARY_DEADLINE_MINUTES:-60}"
poll="${WARREN_NOTARY_POLL_SECONDS:-30}"
pause="${WARREN_NOTARY_RETRY_SECONDS:-20}"
attempts=3

if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
	echo "::error::notarize-pkg.sh takes exactly one pkg or zip that exists, got: $*"
	exit 1
fi
pkg="$1"
case "$pkg" in
*.pkg) staple=true ;;
*.zip) staple=false ;;
*)
	echo "::error::the notary service takes a pkg or a zip, not $(basename "$pkg")"
	exit 1
	;;
esac

# shellcheck source=../scripts/utils/notarytool-auth.sh disable=SC1091
source "$HERE/../scripts/utils/notarytool-auth.sh"
notarytool_auth || exit 1

json_field() { # json_field <name>: from notarytool's one-line JSON on stdin
	sed -n "s/.*\"$1\"[[:space:]]*:[[:space:]]*\"\([^\"]*\)\".*/\1/p" | head -1
}

id=""
for attempt in $(seq 1 "$attempts"); do
	if out="$(xcrun notarytool submit "$pkg" "${NOTARYTOOL_AUTH[@]}" --output-format json)"; then
		id="$(printf '%s' "$out" | json_field id)"
		[ -n "$id" ] && break
	fi
	if [ "$attempt" -lt "$attempts" ]; then
		echo "::warning::the notary upload of $(basename "$pkg") failed (attempt $attempt of $attempts), retrying"
		sleep "$pause"
	fi
done
if [ -z "$id" ]; then
	echo "::error::the notary service took no upload of $(basename "$pkg") in $attempts attempts"
	exit 1
fi
echo "::notice::notary submission $id for $(basename "$pkg")"

deadline=$(($(date +%s) + deadline_minutes * 60))
while :; do
	status=""
	if out="$(xcrun notarytool info "$id" "${NOTARYTOOL_AUTH[@]}" --output-format json)"; then
		status="$(printf '%s' "$out" | json_field status)"
	else
		echo "::warning::no answer from the notary service about $id, asking again"
	fi
	case "$status" in
	Accepted)
		break
		;;
	Invalid | Rejected)
		echo "::error::Apple's notary service answered $status for submission $id"
		xcrun notarytool log "$id" "${NOTARYTOOL_AUTH[@]}"
		exit 1
		;;
	"In Progress" | "") ;;
	*)
		echo "::error::the notary service gave submission $id a status this script does not know: $status"
		exit 1
		;;
	esac
	if [ "$(date +%s)" -ge "$deadline" ]; then
		echo "::error::no notary verdict on submission $id after $deadline_minutes minutes. It keeps running at Apple (xcrun notarytool info $id); a new team's first submissions can be held a day or two for additional analysis. Running this job again uploads a new build."
		exit 1
	fi
	sleep "$poll"
done
echo "notary submission $id: Accepted"
[ "$staple" = true ] || exit 0

for attempt in $(seq 1 "$attempts"); do
	if xcrun stapler staple "$pkg"; then
		xcrun stapler validate "$pkg"
		exit $?
	fi
	if [ "$attempt" -lt "$attempts" ]; then
		echo "::warning::stapling the ticket of $id failed (attempt $attempt of $attempts), retrying"
		sleep "$pause"
	fi
done
echo "::error::the ticket of the accepted submission $id could not be stapled to $(basename "$pkg")"
exit 1
