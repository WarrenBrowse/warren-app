#!/usr/bin/env bash
# The release whose installed clients a check must keep working: the newest tag
# of a series, read from `git ls-remote --tags` output on stdin, leaving out a
# tag on the commit being built. On the build of a release tag, the newest tag
# of its series is that release, which no client runs yet.
#
#   git ls-remote --tags origin 'beta-v[0-9]*' | bash ci/previous-release-tag.sh <commit being built>
#
# Prints nothing when the series has no other tag.
set -euo pipefail

head="${1:?usage: previous-release-tag.sh <commit being built>}"

# An annotated tag is listed twice, its tag object and then `^{}` with the
# commit it names; a lightweight tag once, with its commit. Each tag is matched
# on its commit.
awk -v head="$head" '
	NF < 2 { next }
	{ ref = $2; sub(/^refs\/tags\//, "", ref) }
	ref ~ /\^\{\}$/ { sub(/\^\{\}$/, "", ref); commit[ref] = $1; peeled[ref] = 1; next }
	!(ref in peeled) { commit[ref] = $1 }
	END { for (tag in commit) if (commit[tag] != head) print tag }
' | sort -V | tail -n 1
