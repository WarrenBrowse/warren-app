#!/usr/bin/env bash
# Tests for ci/previous-release-tag.sh, which names the release whose installed
# clients ci/test-previous-release-accepts-hybrid-metadata.sh checks: the
# newest tag of a series, leaving out a tag on the commit being built. On the
# build of a release tag, that tag is the newest of its series; checking it out
# again over the lightweight copy actions/checkout made of it was refused
# ("would clobber existing tag") and failed the release's tests.
#
#   bash ci/test-previous-release-tag.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PICK="$HERE/previous-release-tag.sh"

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
pick() { # pick <commit being built> <ls-remote output>
	printf '%s' "$2" | bash "$PICK" "$1" 2> /dev/null
}

c66=1111111111111111111111111111111111111111
o66=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
c67=2222222222222222222222222222222222222222
o67=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
main=3333333333333333333333333333333333333333

# `git ls-remote --tags` lists an annotated tag twice: the tag object, then
# `^{}` with the commit it names.
annotated="$o66	refs/tags/beta-v1.1.66
$c66	refs/tags/beta-v1.1.66^{}
$o67	refs/tags/beta-v1.1.67
$c67	refs/tags/beta-v1.1.67^{}
"

echo "the commit being built"
check "the build of a release tag checks the release before it" beta-v1.1.66 "$(pick "$c67" "$annotated")"
check "a build of main checks the newest release" beta-v1.1.67 "$(pick "$main" "$annotated")"
check "a tag is matched on the commit it names, not on its tag object" beta-v1.1.67 "$(pick "$o67" "$annotated")"

echo "the series"
lightweight="$c66	refs/tags/beta-v1.1.66
$c67	refs/tags/beta-v1.1.67
"
check "a lightweight tag on the commit being built is left out too" beta-v1.1.66 "$(pick "$c67" "$lightweight")"
versions="$c66	refs/tags/beta-v1.1.9
$c67	refs/tags/beta-v1.1.10
"
check "versions are ordered as versions, 1.1.10 after 1.1.9" beta-v1.1.10 "$(pick "$main" "$versions")"
check "a series whose only tag is the one being built has none" "" "$(pick "$c66" "$c66	refs/tags/v2026.1
")"
check "an empty series has none" "" "$(pick "$main" "")"

echo
echo "$checks checks, $failures failure(s)"
[ "$failures" -eq 0 ]
