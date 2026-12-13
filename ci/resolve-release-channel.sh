#!/usr/bin/env bash
# Resolves the channel, the version and the API host of an app release from
# its tag, and whether the run publishes, as KEY=VALUE lines for
# $GITHUB_OUTPUT. The tag shape is the only thing that picks a channel
# (shared/rules/50-release-channels.md).
#
#   bash ci/resolve-release-channel.sh <ref name> [publish] [channel]
#
# Anything but a release tag is refused: a branch used to fall through to prod,
# so a manual run from main built production artifacts without being a
# release of anything.
#
# `publish` is the workflow_dispatch input of release.yml. A tag push carries
# none, so empty means true and a release stays a release. `false` makes a
# build-only run: every leg builds, nothing reaches a GitHub release, the
# update host or warren-cli. Only such a run may start from a branch, and it
# builds the channel named by `channel` (beta when empty) at the version the
# checkout carries (dist-assets/desktop-product-version.txt, or
# $WARREN_VERSION_FILE). On a tag, `channel` may only repeat what the tag
# shape says.
set -euo pipefail

ref="${1:-}"
publish="${2:-}"
requested="${3:-}"
case "$publish" in
'' | true) publish=true ;;
false) ;;
*)
	echo "::error::publish must be true or false, got '$publish'" >&2
	exit 1
	;;
esac
case "$requested" in
'' | beta | prod) ;;
*)
	echo "::error::channel must be prod or beta, got '$requested'" >&2
	exit 1
	;;
esac

case "$ref" in
beta-v[0-9]*)
	channel=beta
	api_url=https://api.beta.warrenbrowse.com
	version="${ref#beta-v}"
	;;
v[0-9]*)
	channel=prod
	api_url=https://api.warrenbrowse.com
	version="${ref#v}"
	;;
*)
	if [ "$publish" = true ] || [ -z "$ref" ]; then
		echo "::error::'$ref' is not an app release tag (v<version> or beta-v<version>); run this workflow from a release tag, or dispatch it with publish off to build without releasing" >&2
		exit 1
	fi
	here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
	version_file="${WARREN_VERSION_FILE:-$here/../dist-assets/desktop-product-version.txt}"
	version="$(tr -d '[:space:]' < "$version_file")"
	channel="${requested:-beta}"
	case "$channel" in
	beta) api_url=https://api.beta.warrenbrowse.com ;;
	prod) api_url=https://api.warrenbrowse.com ;;
	esac
	requested=""
	;;
esac

if [ -n "$requested" ] && [ "$requested" != "$channel" ]; then
	echo "::error::'$ref' releases the $channel channel, the channel input says $requested" >&2
	exit 1
fi

echo "channel=$channel"
echo "version=$version"
echo "api-url=$api_url"
echo "publish=$publish"
