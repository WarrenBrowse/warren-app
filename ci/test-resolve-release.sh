#!/usr/bin/env bash
# Tests for the release workflow's first two decisions: which channel a ref
# releases (ci/resolve-release-channel.sh), and whether the tagged commit is
# one main already carries (ci/require-tag-on-main.sh).
#
#   bash ci/test-resolve-release.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RESOLVE="$HERE/resolve-release-channel.sh"
ON_MAIN="$HERE/require-tag-on-main.sh"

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
field() { # field <key> <ref>
	bash "$RESOLVE" "$2" 2> /dev/null | sed -n "s/^$1=//p"
}

check "a v tag releases prod" prod "$(field channel v1.2.3)"
check "its version drops the v" 1.2.3 "$(field version v1.2.3)"
check "prod builds against the prod API" https://api.warrenbrowse.com "$(field api-url v1.2.3)"
check "a beta-v tag releases beta" beta "$(field channel beta-v1.1.57)"
check "its version drops the channel prefix" 1.1.57 "$(field version beta-v1.1.57)"
check "beta builds against the beta API" https://api.beta.warrenbrowse.com "$(field api-url beta-v1.1.57)"
check "a branch is no release and is refused" 1 "$(status bash "$RESOLVE" main)"
check "a headless tag is not an app release" 1 "$(status bash "$RESOLVE" daemon-v1.2.3)"
check "no ref is refused" 1 "$(status bash "$RESOLVE" "")"

# The second argument is the dispatch input `publish`. A tag push carries no
# input, so empty must keep a release a release.
field_p() { # field_p <key> <ref> <publish>
	bash "$RESOLVE" "$2" "$3" 2> /dev/null | sed -n "s/^$1=//p"
}
version_file="$(mktemp)"
printf '9.8.7\n' > "$version_file"
proof() { # proof <key> <ref> <publish>
	WARREN_VERSION_FILE="$version_file" bash "$RESOLVE" "$2" "$3" 2> /dev/null | sed -n "s/^$1=//p"
}
check "a tag push publishes" true "$(field_p publish beta-v1.1.57 "")"
check "a tag dispatched with publish on publishes" true "$(field_p publish beta-v1.1.57 true)"
check "a tag dispatched with publish off does not" false "$(field_p publish beta-v1.1.57 false)"
check "and keeps its channel" beta "$(field_p channel beta-v1.1.57 false)"
check "a branch with publish on is still refused" 1 "$(status bash "$RESOLVE" main true)"
check "a branch with publish off is a build-only run" false "$(proof publish ci/proof false)"
check "it builds the beta channel" beta "$(proof channel ci/proof false)"
check "against the beta API" https://api.beta.warrenbrowse.com "$(proof api-url ci/proof false)"
check "at the version the checkout carries" 9.8.7 "$(proof version ci/proof false)"
check "a publish value it does not know is refused" 1 "$(status bash "$RESOLVE" beta-v1.1.57 maybe)"

# The third argument is the dispatch input `channel`. A build-only run of a
# branch takes it, which is how the production path is built end to end
# without a production tag; a tag only accepts the channel its shape names.
proof_c() { # proof_c <key> <ref> <publish> <channel>
	WARREN_VERSION_FILE="$version_file" bash "$RESOLVE" "$2" "$3" "$4" 2> /dev/null | sed -n "s/^$1=//p"
}
check "a build-only run may build the prod channel" prod "$(proof_c channel ci/proof false prod)"
check "against the prod API" https://api.warrenbrowse.com "$(proof_c api-url ci/proof false prod)"
check "still at the version the checkout carries" 9.8.7 "$(proof_c version ci/proof false prod)"
check "and still publishes nothing" false "$(proof_c publish ci/proof false prod)"
check "a build-only run may name the beta channel" beta "$(proof_c channel ci/proof false beta)"
check "an empty channel input keeps the beta default" beta "$(proof_c channel ci/proof false "")"
check "a channel it does not know is refused" 1 \
	"$(WARREN_VERSION_FILE="$version_file" status bash "$RESOLVE" ci/proof false staging)"
check "a tag takes a channel input that agrees with it" beta "$(proof_c channel beta-v1.1.57 false beta)"
check "a tag refuses a channel input that contradicts it" 1 "$(status bash "$RESOLVE" beta-v1.1.57 false prod)"
check "a prod tag refuses the beta input too" 1 "$(status bash "$RESOLVE" v1.2.3 "" beta)"
rm -f "$version_file"

# A repository with main, a commit on main, and a commit only on a side branch.
repo="$(mktemp -d)"
trap 'rm -rf "$repo"' EXIT
git -C "$repo" init -q -b main
git -C "$repo" config user.name test
git -C "$repo" config user.email test@example.invalid
# A developer's global hooks have no say over this scratch repository.
git -C "$repo" config core.hooksPath /dev/null
git -C "$repo" commit -q --allow-empty -m one
git -C "$repo" commit -q --allow-empty -m two
on_main="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -q -b side
git -C "$repo" commit -q --allow-empty -m side
off_main="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -q main
# The guard reads origin/main, as a checkout of the workflow sees it.
git -C "$repo" update-ref refs/remotes/origin/main "$on_main"

check "a commit main carries may be released" 0 \
	"$(cd "$repo" && status bash "$ON_MAIN" "$on_main")"
check "an older commit of main may be released" 0 \
	"$(cd "$repo" && status bash "$ON_MAIN" "$on_main~1")"
check "a commit main does not carry is refused" 1 \
	"$(cd "$repo" && status bash "$ON_MAIN" "$off_main")"
check "an unknown commit is refused" 1 \
	"$(cd "$repo" && status bash "$ON_MAIN" 0123456789abcdef0123456789abcdef01234567)"

# A failed Release run re-signs the channel's manifests (the self-heal of
# refresh-update-metadata.yml). Only a release does that: a run of a branch,
# or a build-only run, must leave the update host alone.
refresh="$HERE/../.github/workflows/refresh-update-metadata.yml"
guard="$(grep -cF "(github.event_name != 'workflow_run' || github.event.workflow_run.conclusion == 'failure' && (startsWith(github.event.workflow_run.head_branch, 'v') || startsWith(github.event.workflow_run.head_branch, 'beta-v')) && !startsWith(github.event.workflow_run.display_title, 'Build-only')) &&" "$refresh")"
check "both channels self-heal only after a failed release, never a branch or build-only run" 2 "$guard"
# The refresh recognises a build-only run by its name, which only a dispatch
# with publish off may carry: a tag push has no inputs, and a loose
# `inputs.publish == false` would name every tag push build-only too.
check "release.yml names a build-only run, and only that" 1 \
	"$(grep -cF "run-name: \${{ github.event_name == 'workflow_dispatch' && !inputs.publish && format('Build-only release run of {0}', github.ref_name) || '' }}" "$HERE/../.github/workflows/release.yml")"

check "release.yml hands the channel input to the resolver" 1 \
	"$(grep -cF 'bash ci/resolve-release-channel.sh "$GITHUB_REF_NAME" "$INPUT_PUBLISH" "$INPUT_CHANNEL"' "$HERE/../.github/workflows/release.yml")"
check "and the publish decision to the signing identity gate" 1 \
	"$(grep -cF 'bash ci/require-signing-identities.sh "$WARREN_CHANNEL" "$WARREN_PUBLISH"' "$HERE/../.github/workflows/release.yml")"

echo
echo "$checks checks, $failures failed"
[ "$failures" -eq 0 ]
