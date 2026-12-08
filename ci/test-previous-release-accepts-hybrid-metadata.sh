#!/usr/bin/env bash
# the_previous_release_deserializer_accepts_hybrid_metadata
#
# The update pipeline adds a composite signature set entry beside the legacy
# signature, and the clients already installed must keep installing what it
# signs. This check takes the newest release tag of each channel series,
# replaces that release's test metadata with mullvad-update/
# test-version-response-hybrid.json (made by the new signer with the same test
# legacy key, update-testdata.sh), and runs that release's own deserializer
# test on it: accepted as valid, refused once expired, refused below a version
# floor.
#
#   bash ci/test-previous-release-accepts-hybrid-metadata.sh [<tag>...]
#
# The release is checked out as a worktree beside this checkout, so its path
# dependencies resolve to the same sibling repositories (../warrenguard,
# ../warren-contract, ../warren-sdk-rs).
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
fixture="$repo/mullvad-update/test-version-response-hybrid.json"
[ -f "$fixture" ] || { echo "missing $fixture" >&2; exit 1; }

# The newest tag of a series, read from origin: a CI checkout is shallow and
# carries no tags.
newest_tag() { # newest_tag <glob>
	git -C "$repo" ls-remote --tags --refs origin "$1" \
		| sed 's#.*refs/tags/##' | sort -V | tail -n 1
}

tags=("$@")
if [ "${#tags[@]}" -eq 0 ]; then
	for series in 'v[0-9]*' 'beta-v[0-9]*'; do
		tag="$(newest_tag "$series")"
		[ -n "$tag" ] && tags+=("$tag")
	done
fi
[ "${#tags[@]}" -gt 0 ] || { echo "no release tag found on origin" >&2; exit 1; }

prev="$(dirname "$repo")/warren-app-previous-release"
cleanup() {
	git -C "$repo" worktree remove --force "$prev" > /dev/null 2>&1 || true
}
trap cleanup EXIT

for tag in "${tags[@]}"; do
	echo "release $tag"
	cleanup
	git -C "$repo" fetch --quiet --depth 1 --no-tags origin "refs/tags/$tag:refs/tags/$tag"
	git -C "$repo" worktree add --quiet --detach "$prev" "$tag"
	cp "$fixture" "$prev/mullvad-update/test-version-response.json"
	# The release's lock names the sibling crates at its own pins; the siblings
	# here are newer, so the lock is re-resolved rather than enforced.
	(cd "$prev" && CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo/target}" cargo test --quiet \
		-p mullvad-update --lib -- \
		format::deserializer::test::test_response_deserialization_and_verification --exact)
	echo "  ok   $tag accepts hybrid metadata"
done
