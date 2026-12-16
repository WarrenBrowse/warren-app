#!/usr/bin/env bash
#
# Codemagic `windows-release` workflow: the NSIS/MSI installers of one channel,
# staged under their release names, for release.yml's build-windows job to
# publish. Runs on a native x64 machine; the x86_64 target stays explicit so
# the output paths are the ones build.sh and the stage script expect.
#
#   ci/codemagic/windows-release.sh <prepare|sources|build|stage>
#
# One Codemagic step per phase, so the GitHub job shows which phase is running
# and each phase's log as soon as it ends: a running step's log cannot be read.
# Every phase re-enters the tool environment, which costs nothing once the
# first phase (or the cache) has put the tools on disk.
set -euo pipefail
source ci/codemagic/windows-common.sh

enter_tools() {
    install_toolchains
    timed install_node "$(node -p "require('./desktop/package.json').volta.node")"
}

case "${1:?usage: windows-release.sh <prepare|sources|build|stage>}" in
    prepare)
        prepare_tree
        enter_tools
        ;;
    sources)
        enter_tools
        timed checkout_siblings
        bash ci/check-quinn-fork-lock.sh
        timed bash ci/fetch-warren-relays.sh "$WARREN_API_URL"
        ;;
    build)
        enter_tools
        # The Certum certificate's key stays in Certum's cloud: signed in,
        # SimplySign Desktop presents it as a virtual smart card and signtool
        # finds it by thumbprint. release.yml hands the account to a
        # production build only; without it the build is unsigned.
        sign=()
        if [ -n "${SIMPLYSIGN_USER:-}" ]; then
            . ci/codemagic/windows-signtool.sh
            PATH="$(windows_signtool_dir "/c/Program Files (x86)/Windows Kits/10/bin")":"$PATH"
            timed pwsh -NoProfile -NonInteractive -File ci/codemagic/simplysign-login.ps1
            export CERT_HASH="$SIMPLYSIGN_CERT_SHA1"
            sign=(--sign)
        else
            echo "::warning::SIMPLYSIGN_USER not set; producing an unsigned build"
        fi
        export TARGETS=x86_64-pc-windows-msvc
        [ "$WARREN_CHANNEL" = beta ] && export WARREN_PRODUCT_ENV=beta
        timed ./build.sh --optimize "${sign[@]}"
        bash ci/check-nsis-stub.sh dist/*.exe
        bash ci/check-pe-hardening.sh dist-assets/warren-daemon.exe dist-assets/warren.exe \
            dist-assets/warren-problem-report.exe dist-assets/warren-setup.exe \
            windows/winfw/bin/x64-Release/winfw.dll \
            dist-assets/binaries/x86_64-pc-windows-msvc/wintun/wintun.dll
        ;;
    stage)
        stage_env=prod
        [ "$WARREN_CHANNEL" = beta ] && stage_env=beta
        bash ci/stage-release-assets.sh windows "$WARREN_VERSION" "$stage_env"
        export_outputs release-assets/*
        ;;
    *)
        echo "unknown phase: $1" >&2
        exit 2
        ;;
esac
