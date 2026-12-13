#!/usr/bin/env bash

# This script is used to build, and optionally sign the app.
# See `README.md` for further instructions.

set -euo pipefail

SCRIPT_DIR="$( cd "$( dirname "${BASH_SOURCE[0]}" )" && pwd )"
cd "$SCRIPT_DIR"

source scripts/utils/host
source scripts/utils/log

################################################################################
# Analyze environment and parse arguments
################################################################################

RUSTC_VERSION=$(rustc --version)
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"target"}

# Compiled product environment (prod | staging | beta). ONE selector for the
# whole pipeline: exported so the cargo builds (warren-product-env crate:
# API host, update channel, install paths), the vite define (renderer/main
# constants) and electron-builder (tasks/distribution.cjs: product name,
# app id, artifact names) all agree. Default prod.
#
# The --prod/--beta/--staging flags are pulled out of the command line before
# anything else: the selector has to be settled before the first build step,
# and before the header that announces which environment is being built. The
# env var stays the interface CI and the release workflow use.
BUILD_ARGS=()
for arg in "$@"; do
    case $arg in
        --prod)    WARREN_PRODUCT_ENV="prod";;
        --beta)    WARREN_PRODUCT_ENV="beta";;
        --staging) WARREN_PRODUCT_ENV="staging";;
        *) BUILD_ARGS+=("$arg");;
    esac
done
set -- ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"}

WARREN_PRODUCT_ENV=${WARREN_PRODUCT_ENV:-"prod"}
case $WARREN_PRODUCT_ENV in
    prod|staging|beta) ;;
    *)
        log_error "WARREN_PRODUCT_ENV must be prod|staging|beta, got: $WARREN_PRODUCT_ENV"
        exit 1
        ;;
esac
export WARREN_PRODUCT_ENV

echo "Computing build version..."
PRODUCT_VERSION=$(cargo run -q --bin mullvad-version)
if [[ "$WARREN_PRODUCT_ENV" == "prod" ]]; then
    log_header "Building Warren VPN $PRODUCT_VERSION"
else
    log_header "Building Warren VPN $PRODUCT_VERSION (product env: $WARREN_PRODUCT_ENV)"
fi

# If compiler optimization and artifact compression should be turned on or not
OPTIMIZE="false"
# If the produced binaries should be signed (Windows + macOS only)
SIGN="false"
# If the produced app and pkg should be notarized by apple (macOS only)
NOTARIZE="false"
# If a macOS or Windows build should create an installer artifact working on both
# x86 and arm64
UNIVERSAL="false"
# If only the daemon should be built and packaged separately (.deb and .rpm).
DAEMON_ONLY="false"

while [[ "$#" -gt 0 ]]; do
    case $1 in
        --optimize) OPTIMIZE="true";;
        --sign)     SIGN="true";;
        --notarize) NOTARIZE="true";;
        --universal)
            if [[ "$(uname -s)" != "Darwin" && "$(uname -s)" != "MINGW"* ]]; then
                log_error "--universal only works on macOS and Windows"
                exit 1
            fi
            UNIVERSAL="true"
            ;;
        --daemon-only) DAEMON_ONLY="true";;
        *)
            log_error "Unknown parameter: $1"
            exit 1
            ;;
    esac
    shift
done

# Check if we are a building a release. Meaning we are configured to build with optimizations,
# sign the artifacts, AND we are currently building on a release git tag.
# Everything that is not a release build is called a "dev build" and has "-dev-{commit hash}"
# appended to the version name.
IS_RELEASE="false"
if [[ "$SIGN" == "true" && "$OPTIMIZE" == "true" && "$PRODUCT_VERSION" != *"-dev-"* ]]; then
    IS_RELEASE="true"
fi

################################################################################
# Configure build
################################################################################

CARGO_ARGS=()
NPM_PACK_ARGS=()

if [[ -n ${TARGETS:-""} ]]; then
    NPM_PACK_ARGS+=(--targets "${TARGETS[*]}")
fi

NPM_PACK_ARGS+=(--host-target-triple "$HOST")


if [[ "$UNIVERSAL" == "true" ]]; then
    if [[ -n ${TARGETS:-""} ]]; then
        log_error "'TARGETS' and '--universal' cannot be specified simultaneously."
        exit 1
    else
        log_info "Building universal distribution"
    fi

    # Universal builds package targets for both aarch64 and x86_64. We leave the target
    # corresponding to the host machine empty to avoid rebuilding multiple times.
    # When the --target flag is provided to cargo it always puts the build in the target/$ENV_TARGET
    # folder even when it matches you local machine, as opposed to just the target folder.
    # This causes the cached build not to get used when later running e.g.
    # 'cargo run --bin warren --shell-completions'.
    case $HOST in
        x86_64-apple-darwin) TARGETS=("" aarch64-apple-darwin);;
        aarch64-apple-darwin) TARGETS=("" x86_64-apple-darwin);;
        x86_64-pc-windows-msvc) TARGETS=("" aarch64-pc-windows-msvc);;
        aarch64-pc-windows-msvc) TARGETS=("" x86_64-pc-windows-msvc);;
    esac

    NPM_PACK_ARGS+=(--universal)
fi

if [[ "$OPTIMIZE" == "true" ]]; then
    CARGO_ARGS+=(--release)
    RUST_BUILD_MODE="release"
    NPM_PACK_ARGS+=(--release)
    if [[ "$(uname -s)" == "Darwin" ]]; then
        CARGO_ARGS+=(--config "$SCRIPT_DIR/building/macos-release-strip.toml")
    fi
else
    RUST_BUILD_MODE="debug"
    NPM_PACK_ARGS+=(--no-compression)
fi
# The cargo builds that are part of the C++ builds only enforce `--locked` when built
# in release mode. And we must enforce `--locked` for all signed builds. So we enable
# release mode if either optimizations or signing is enabled.
if [[ "$OPTIMIZE" == "true" || "$SIGN" == "true" ]]; then
    CPP_BUILD_MODE="Release"
else
    CPP_BUILD_MODE="Debug"
fi

function assert_clean_working_directory {
    if [[ -n "$(git status --porcelain)" ]]; then
        log_error "Dirty working directory!"
        log_error "Release builds are not allowed on dirty working directories!"
        exit 1
    fi
}

# Guard against the silent quinn de-patch that once shipped a build without the
# Warren GSO/obfuscation patches. The app consumes the fork directly as the
# `warren-quinn` git-dep via `[patch.crates-io]`; if the lock ever re-resolves
# to upstream quinn the patch is silently dropped. Assert the lock still pins
# the fork before an expensive release/signed build (the SDK/engine/contract
# siblings are plain path-deps and need no pin here).
function assert_quinn_fork_locked {
    local lock_file="$SCRIPT_DIR/Cargo.lock"
    if [[ ! -f "$lock_file" ]]; then
        log_error "Missing $lock_file: cannot verify the quinn fork is locked."
        exit 1
    fi
    if ! grep -q 'warren-quinn' "$lock_file"; then
        log_error "Cargo.lock does not pin the warren-quinn fork: the"
        log_error "[patch.crates-io] git-dep is not locked and the build would"
        log_error "ship upstream quinn WITHOUT the Warren GSO/obfuscation patches."
        log_error "Regenerate Cargo.lock with the quinn-fork present and commit it."
        exit 1
    fi
    log_info "quinn fork verified: Cargo.lock pins warren-quinn"
}

if [[ "$OPTIMIZE" == "true" || "$SIGN" == "true" ]]; then
    # Release/signed builds must embed the quinn fork. Verify before the
    # expensive build, not only in CI.
    assert_quinn_fork_locked
    # An optimized build is a published one, signed or not: it builds the
    # dependency set the lockfile records, never a fresh resolution.
    CARGO_ARGS+=(--locked)
    # Nor does it carry the build machine's paths (panic locations, debug
    # info): they expose the runner's layout and make two builds of one
    # commit differ. A --config array is appended to the per-target rustflags
    # of .cargo/config.toml, where RUSTFLAGS would replace them.
    remap_flags=()
    for remap in $(building/rustc-remap-path-prefix.sh | sed 's/--remap-path-prefix //g'); do
        from="${remap%%=*}"
        # rustc sees native paths on Windows, never Git Bash's /c/... form.
        if [[ "$(uname -s)" == "MINGW"* ]]; then
            from="$(cygpath -m "$from")"
        fi
        remap_flags+=("'--remap-path-prefix=$from=${remap#*=}'")
    done
    CARGO_ARGS+=(--config "target.'cfg(all())'.rustflags=[$(IFS=,; echo "${remap_flags[*]}")]")
fi

if [[ "$SIGN" == "true" ]]; then
    # Refuse to build signed builds on dirty working directories. Prevents release builds
    # from being built from potentially modified code/assets.
    assert_clean_working_directory

    # Accept Warren-prefixed env vars in parallel to upstream Mullvad CSC_*.
    # When the Warren variant is set, it takes precedence. This lets CI release
    # workflows use GitHub Secrets named WARREN_CSC_* (Warren-owned signing assets)
    # without colliding with a developer's local upstream Mullvad signing setup.
    : "${CSC_LINK:=${WARREN_CSC_LINK_MACOS:-${WARREN_CSC_LINK:-}}}"
    : "${CSC_KEY_PASSWORD:=${WARREN_CSC_KEY_PASSWORD_MACOS:-${WARREN_CSC_KEY_PASSWORD:-}}}"
    # electron-builder signs the pkg with the Developer ID Installer identity,
    # a certificate of its own; without it the pkg comes out unsigned and
    # notarization refuses it.
    : "${CSC_INSTALLER_LINK:=${WARREN_CSC_INSTALLER_LINK_MACOS:-}}"
    : "${CSC_INSTALLER_KEY_PASSWORD:=${WARREN_CSC_INSTALLER_KEY_PASSWORD_MACOS:-}}"
    : "${CERT_HASH:=${WARREN_CERT_HASH:-}}"
    export CSC_LINK CSC_KEY_PASSWORD CSC_INSTALLER_LINK CSC_INSTALLER_KEY_PASSWORD CERT_HASH

    if [[ "$(uname -s)" == "Darwin" ]]; then
        log_info "Configuring environment for signing of binaries"
        if [[ -z ${CSC_LINK-} ]]; then
            log_error "Neither CSC_LINK nor WARREN_CSC_LINK_MACOS is set. One must point to a"
            log_error "file containing the private key used for signing of binaries."
            exit 1
        fi
        if [[ -z ${CSC_KEY_PASSWORD-} ]]; then
            read -rsp "CSC_KEY_PASSWORD = " CSC_KEY_PASSWORD
            echo ""
            export CSC_KEY_PASSWORD
        fi
        # Unset rather than empty: electron-builder then looks for the
        # installer identity in the keychain, as it always did locally.
        if [[ -z ${CSC_INSTALLER_LINK-} ]]; then
            unset CSC_INSTALLER_LINK CSC_INSTALLER_KEY_PASSWORD
        fi
        # macOS: This needs to be set to 'true' to activate signing, even when CSC_LINK is set.
        export CSC_IDENTITY_AUTO_DISCOVERY=true
    elif [[ "$(uname -s)" == "MINGW"* ]]; then
        # Windows supports two signing backends, selected by
        # WARREN_WIN_SIGN_BACKEND (consumed by the sign_win function):
        #   - "trusted-signing": Azure Trusted Signing (cloud HSM). No local
        #     certificate or thumbprint; auth comes from the AZURE_* env vars.
        #   - "thumbprint" (default): legacy signtool -sha1 against a cert
        #     already imported into the Windows cert store (CERT_HASH).
        if [[ "${WARREN_WIN_SIGN_BACKEND:-thumbprint}" == "trusted-signing" ]]; then
            : "${WARREN_TS_DLIB:?WARREN_TS_DLIB must point to Azure.CodeSigning.Dlib.dll}"
            : "${WARREN_TS_METADATA:?WARREN_TS_METADATA must point to the Trusted Signing metadata JSON}"
        elif [[ -z ${CERT_HASH-} ]]; then
            log_error "Neither CERT_HASH nor WARREN_CERT_HASH is set. One must be set to the"
            log_error "thumbprint of the signing certificate (or set"
            log_error "WARREN_WIN_SIGN_BACKEND=trusted-signing to use Azure Trusted Signing)."
            exit 1
        fi

        unset CSC_LINK CSC_KEY_PASSWORD CSC_INSTALLER_LINK CSC_INSTALLER_KEY_PASSWORD
        export CSC_IDENTITY_AUTO_DISCOVERY=false
    else
        unset CSC_LINK CSC_KEY_PASSWORD CSC_INSTALLER_LINK CSC_INSTALLER_KEY_PASSWORD
        export CSC_IDENTITY_AUTO_DISCOVERY=false
    fi
else
    log_info "!! Unsigned build. Not for general distribution !!"
    unset CSC_LINK CSC_KEY_PASSWORD
    export CSC_IDENTITY_AUTO_DISCOVERY=false
fi

if [[ "$NOTARIZE" == "true" ]]; then
    NPM_PACK_ARGS+=(--notarize)
fi

if [[ "$IS_RELEASE" == "true" ]]; then
    log_info "Removing old Rust build artifacts..."
    cargo clean
fi
# Only an unoptimized dev build may override the API server at runtime: every
# optimized build is one CI publishes, signed or not.
if [[ "$OPTIMIZE" != "true" ]]; then
    CARGO_ARGS+=(--features api-override)
fi

# Make Windows builds include a manifest in the daemon binary declaring it must
# be run as admin.
if [[ "$(uname -s)" == "MINGW"* ]]; then
    export MULLVAD_ADD_MANIFEST="1"
fi

################################################################################
# Compile and build
################################################################################

# Sign all binaries passed as arguments to this function.
#
# The signing backend is selected by WARREN_WIN_SIGN_BACKEND:
#   - "trusted-signing": Azure Trusted Signing (cloud HSM, no local .pfx or
#     hardware token). signtool loads the Azure dlib (WARREN_TS_DLIB) and reads
#     the account/profile from the metadata file (WARREN_TS_METADATA); Azure
#     authentication is taken from the standard AZURE_* env vars by the SDK.
#   - "thumbprint" (default): legacy signtool -sha1 against a certificate that
#     is already present in the Windows cert store (CERT_HASH). Only valid for
#     pre-June-2023 certs, internal/self-signed certs, or a self-hosted runner
#     physically holding a hardware token. Public OV/EV certs issued today can
#     no longer be exported as a .pfx, so new setups should use trusted-signing.
function sign_win {
    local NUM_RETRIES=3
    local backend="${WARREN_WIN_SIGN_BACKEND:-thumbprint}"
    local -a sign_args

    case "$backend" in
        trusted-signing)
            : "${WARREN_TS_DLIB:?WARREN_TS_DLIB must point to Azure.CodeSigning.Dlib.dll}"
            : "${WARREN_TS_METADATA:?WARREN_TS_METADATA must point to the Trusted Signing metadata JSON}"
            sign_args=(
                -v -debug
                -fd SHA256
                -tr "${WARREN_TS_TIMESTAMP_URL:-http://timestamp.acs.microsoft.com}" -td SHA256
                -d "Warren VPN"
                -du "https://github.com/WarrenBrowse/warren-app"
                -dlib "$WARREN_TS_DLIB"
                -dmdf "$WARREN_TS_METADATA"
            )
            ;;
        thumbprint)
            : "${CERT_HASH:?The CERT_HASH environment variable must be set to the thumbprint of the signing key}"
            sign_args=(
                -tr http://timestamp.digicert.com -td sha256
                -fd sha256 -d "Warren VPN"
                -du "https://github.com/WarrenBrowse/warren-app"
                -sha1 "$CERT_HASH"
            )
            ;;
        *)
            log_error "Unknown WARREN_WIN_SIGN_BACKEND='$backend' (expected 'trusted-signing' or 'thumbprint')"
            return 1
            ;;
    esac

    for binary in "$@"; do
        # Try multiple times in case the timestamp server cannot
        # be contacted.
        for i in $(seq 0 ${NUM_RETRIES}); do
            log_info "Signing $binary..."
            if signtool sign "${sign_args[@]}" "$binary"
            then
                break
            fi

            if [ "$i" -eq "${NUM_RETRIES}" ]; then
                return 1
            fi

            sleep 1
        done
    done
    return 0
}

# Build the daemon and other Rust/C++ binaries, optionally
# sign them, and copy to `dist-assets/`.
function build {
    local specified_target=${1:-""}
    local current_target=${specified_target:-"$HOST"}
    local for_target_string
    if [[ -n $specified_target ]]; then
        for_target_string=" for $current_target"
    else
        for_target_string=" for local target $HOST"
    fi

    ################################################################################
    # Compile and link all binaries.
    ################################################################################

    log_header "Building Rust code in $RUST_BUILD_MODE mode using $RUSTC_VERSION$for_target_string"

    local cargo_target_arg=()
    if [[ -n $specified_target ]]; then
        cargo_target_arg+=(--target="$specified_target")
    fi

    local cargo_features=()

    local cargo_crates_to_build=(
        -p mullvad-daemon --bin warren-daemon
        -p mullvad-cli --bin warren
        -p mullvad-setup --bin warren-setup
        -p mullvad-problem-report --bin warren-problem-report
    )
    if [[ ("$(uname -s)" == "Linux") ]]; then
        cargo_crates_to_build+=(-p mullvad-exclude --bin warren-exclude --bin warren-include)
        # NetworkManager VPN service plugin: what makes the desktop's own
        # network indicator show Warren as a VPN.
        cargo_crates_to_build+=(-p warren-nm-vpn-service --bin warren-nm-vpn-service)
    fi

    if [[ ("$(uname -s)" == "Linux") ]]; then
        # Check for vendored C-libraries.
        local clib_dir="${SCRIPT_DIR}/dist-assets/binaries/${current_target}"
        local libmnl_file="${clib_dir}/libmnl.a"
        local libnftnl_file="${clib_dir}/libnftnl.a"
        if [ ! -f "${libmnl_file}" ] || [ ! -f "${libnftnl_file}" ]; then
             log_warn "Libraries not found at ${clib_dir}/*"
             log_warn "Check \"dist-assets/binaries\" for build details!"
        fi
    fi

    # bash 3.2 (macOS system bash) errors on "${empty[@]}" under `set -u`; guard the
    # two arrays that are empty on a local, no-features build with the ${a[@]+"${a[@]}"} idiom.
    cargo build ${cargo_target_arg[@]+"${cargo_target_arg[@]}"} ${cargo_features[@]+"${cargo_features[@]}"} "${CARGO_ARGS[@]}" "${cargo_crates_to_build[@]}"

    ################################################################################
    # Move binaries to correct locations in dist-assets
    ################################################################################

    # All the binaries produced by cargo that we want to include in the app
    if [[ ("$(uname -s)" == "Darwin") ]]; then
        BINARIES=(
            warren-daemon
            warren
            warren-problem-report
            warren-setup
        )
    elif [[ ("$(uname -s)" == "Linux") ]]; then
        BINARIES=(
            warren-daemon
            warren
            warren-problem-report
            warren-setup
            warren-exclude
            warren-include
            warren-nm-vpn-service
        )
    elif [[ ("$(uname -s)" == "MINGW"*) ]]; then
        BINARIES=(
            warren-daemon.exe
            warren.exe
            warren-problem-report.exe
            warren-setup.exe
        )
    fi

    if [[ -n $specified_target ]]; then
        local cargo_output_dir="$CARGO_TARGET_DIR/$specified_target/$RUST_BUILD_MODE"
        # pack-windows.cjs keys the app-binary directory (DIST_SUBDIR) to the
        # target arch, not the build host: x64 binaries live at dist-assets/
        # (DIST_SUBDIR=''), arm64 under the triple subdir. On an x86_64 host the
        # x64 build is the "local" empty-target build and already lands at
        # dist-assets/; when cross-building x64 from an aarch64 host it is an
        # explicit target, so it must land at dist-assets/ too, otherwise
        # electron-builder cannot find dist-assets/warren.exe.
        local destination_dir
        if [[ "$specified_target" == "x86_64-pc-windows-msvc" ]]; then
            destination_dir="dist-assets"
        else
            # To make it easier to package multiple targets, the binaries are
            # located in a directory with the name of the target triple.
            destination_dir="dist-assets/$specified_target"
        fi
        mkdir -p "$destination_dir"
    else
        local cargo_output_dir="$CARGO_TARGET_DIR/$RUST_BUILD_MODE"
        local destination_dir="dist-assets"
    fi

    for binary in "${BINARIES[@]}"; do
        local source="$cargo_output_dir/$binary"
        local destination="$destination_dir/$binary"

        log_info "Copying $source => $destination"
        cp "$source" "$destination"

        if [[ "$SIGN" == "true" && "$(uname -s)" == "MINGW"* ]]; then
            sign_win "$destination"
        fi
    done
}

if [[ "$(uname -s)" == "MINGW"* ]]; then
    if [[ "$IS_RELEASE" == "true" ]]; then
        ./build-windows-modules.sh clean
    else
        echo "Will NOT clean intermediate files in ./windows/**/bin/ in dev builds"
    fi

    # The WFP object keys are derived from a preprocessor define that changes
    # with the product environment, and the release job builds prod then beta
    # in the SAME tree. MSBuild's up-to-date check is not something to bet the
    # firewall isolation on: a stale winfw.dll would ship beta carrying
    # production's WFP keys, silently undoing the isolation with no error
    # anywhere. Force a clean whenever the environment changed.
    warren_env_stamp="windows/.warren-product-env"
    if [[ "$(cat "$warren_env_stamp" 2>/dev/null)" != "${WARREN_PRODUCT_ENV:-prod}" ]]; then
        log_header "Product environment changed, cleaning C++ intermediates"
        ./build-windows-modules.sh clean
        printf '%s\n' "${WARREN_PRODUCT_ENV:-prod}" > "$warren_env_stamp"
    fi

    for t in "${TARGETS[@]:-"$HOST"}"; do
        case "${t:-"$HOST"}" in
            x86_64-pc-windows-msvc) CPP_BUILD_TARGET=x64;;
            aarch64-pc-windows-msvc) CPP_BUILD_TARGET=ARM64;;
            *)
                log_error "Unknown Windows target: $t"
                exit 1
                ;;
        esac

        log_header "Building C++ code in $CPP_BUILD_MODE mode for $CPP_BUILD_TARGET"
        CPP_BUILD_MODES=$CPP_BUILD_MODE CPP_BUILD_TARGETS=$CPP_BUILD_TARGET ./build-windows-modules.sh

        if [[ "$SIGN" == "true" ]]; then
            CPP_BINARIES=(
                "windows/winfw/bin/$CPP_BUILD_TARGET-$CPP_BUILD_MODE/winfw.dll"
                # The nsis plugin is always built in 32 bit release mode
                windows/nsis-plugins/bin/Win32-Release/*.dll
            )
            sign_win "${CPP_BINARIES[@]}"
        fi
    done
fi

for t in "${TARGETS[@]:-""}"; do
    build "$t"
done


################################################################################
# Package app.
################################################################################

log_header "Preparing for packaging Warren VPN $PRODUCT_VERSION"

if [[ "$(uname -s)" == "Darwin" || "$(uname -s)" == "Linux" ]]; then
    mkdir -p "build/shell-completions"
    for sh in bash zsh fish; do
        log_info "Generating shell completion script for $sh..."
        cargo run --bin warren "${CARGO_ARGS[@]}" -- shell-completions "$sh" \
            "build/shell-completions/"
    done
else
    mkdir -p "build"
fi

# The two relay-list resources the daemon reads at boot. Shared with the
# headless macOS/Windows bundles, which are assembled from a plain `cargo
# build` and never reach this script, so the bytes live in one place.
log_info "Staging the daemon relay-list resources..."
bash ci/stage-daemon-resources.sh

# Every target gets both a .deb and an .rpm, or the build fails: a release
# that came out without one of the two used to exit 0.
function build_daemon_packages {
    local pkg_failures=0

    for specified_target in "${TARGETS[@]:-""}"; do
        local current_target=${specified_target:-"$HOST"}
        local arch="${current_target%%-*}"

        local pkg_args=(-p mullvad-daemon)
        if [[ -n "$specified_target" ]]; then
            pkg_args+=(--target "$specified_target")
        fi

        local deb_arch="${arch}"
        local rpm_arch="${arch}"

        case $arch in
            x86_64) deb_arch="amd64";;
            aarch64) deb_arch="arm64";;
            riscv64gc)
                deb_arch="riscv64"
                rpm_arch="riscv64"
                ;;
        esac

        # The package NAME stays warren-vpn-daemon in every environment: the
        # headless build is one Warren daemon per machine (the manifest
        # conflicts with every GUI package), so nothing has to co-install. The
        # FILE name carries the environment, because an operator downloading a
        # package has no other way to see which API host it will talk to, and
        # picking the wrong one points a server at the wrong network.
        local env_tag=""
        [[ "$WARREN_PRODUCT_ENV" != "prod" ]] && env_tag="-${WARREN_PRODUCT_ENV}"
        local deb_name="warren-vpn-daemon${env_tag}_${PRODUCT_VERSION}_${deb_arch}.deb"
        local rpm_name="warren-vpn-daemon${env_tag}_${PRODUCT_VERSION}_${rpm_arch}.rpm"
        local deb_file="dist/${deb_name}"
        local rpm_file="dist/${rpm_name}"

        if cargo deb --help &> /dev/null ; then
            log_info "Packaging Debian (*.deb) package for ${arch}..."
            if cargo deb "${pkg_args[@]}" \
                     --deb-version "${PRODUCT_VERSION}" --no-build \
                     -o "${deb_file}" ; then
                log_info "Packaged $deb_file"
            else
                log_error "Failed to package $deb_file"
                pkg_failures=$((pkg_failures + 1))
            fi
        else
            log_error "Unable to package Debian package."
            log_error "Please run \"cargo install cargo-deb\" to complete."
            pkg_failures=$((pkg_failures + 1))
        fi

        if cargo generate-rpm --help &> /dev/null ; then
            log_info "Packaging Fedora (*.rpm) package for ${arch}..."
            # RPM versions forbid '-'; dev builds carry "-dev-<sha>". Map '-' to
            # '~' (a valid RPM pre-release separator) so dev/rc builds package too.
            local rpm_version="${PRODUCT_VERSION//-/\~}"
            if cargo generate-rpm "${pkg_args[@]}" \
                     -s "version = \"${rpm_version}\"" \
                     -o "${rpm_file}" ; then
                log_info "Packaged $rpm_file"
            else
                log_error "Failed to package $rpm_file"
                pkg_failures=$((pkg_failures + 1))
            fi
        else
            log_error "Unable to package Fedora package."
            log_error "Please run \"cargo install cargo-generate-rpm\" to complete."
            pkg_failures=$((pkg_failures + 1))
        fi
    done

    [ "$pkg_failures" -eq 0 ]
}

if [[ "$DAEMON_ONLY" == "false" ]]; then

    log_header "Installing JavaScript dependencies"

    pushd desktop
    npm run ci

    pushd packages/mullvad-vpn

    log_header "Packing Warren VPN $PRODUCT_VERSION artifact(s)"

    case "$(uname -s)" in
        Linux*)     npm run pack:linux -- "${NPM_PACK_ARGS[@]}";;
        Darwin*)    npm run pack:mac -- "${NPM_PACK_ARGS[@]}";;
        MINGW*)     npm run pack:win -- "${NPM_PACK_ARGS[@]}";;
    esac
    popd
    popd

    # Beta 1.1.60 shipped a native module dyld refused, and the menu bar icon
    # stopped answering. The installer's payload is what users get, so that is
    # what gets checked.
    if [[ "$(uname -s)" == "Darwin" ]]; then
        for pkg in dist/*"$PRODUCT_VERSION"*.pkg; do
            log_info "Checking that dyld loads every binary in $pkg"
            pkg_check_dir="$(mktemp -d)"
            pkgutil --expand-full "$pkg" "$pkg_check_dir/payload"
            python3 -I ci/check-macho-loadable.py "$pkg_check_dir/payload"
            rm -rf "$pkg_check_dir"
        done
    fi
else
    log_header "Packing Warren VPN daemon-only packages $PRODUCT_VERSION"

    build_daemon_packages
fi

# When signing is enabled, we check that the working directory is clean before building,
# further up. Now verify that this is still true. The build process should never make the
# working directory dirty.
# This could for example happen if lockfiles are outdated, and the build process updates them.
if [[ "$SIGN" == "true" ]]; then
    assert_clean_working_directory
fi

# sign installer on Windows
if [[ "$SIGN" == "true" && "$(uname -s)" == "MINGW"* ]]; then
    for installer_path in dist/*"$PRODUCT_VERSION"*.exe; do
        log_info "Signing $installer_path"
        sign_win "$installer_path"
    done
fi

# pack universal installer on Windows
if [[ "$UNIVERSAL" == "true" && "$(uname -s)" == "MINGW"* ]]; then
    WIN_PACK_ARGS=()
    if [[ "$OPTIMIZE" == "true" ]]; then
        WIN_PACK_ARGS+=(--optimize)
    fi
    ./desktop/scripts/pack-universal-win.sh \
        --x64-installer "$SCRIPT_DIR/dist/"*"$PRODUCT_VERSION"_x64.exe \
        --arm64-installer "$SCRIPT_DIR/dist/"*"$PRODUCT_VERSION"_arm64.exe \
        "${WIN_PACK_ARGS[@]}"
    if [[ "$SIGN" == "true" ]]; then
        assert_clean_working_directory
        sign_win "dist/WarrenVPN-${PRODUCT_VERSION}.exe"
    fi
fi

# notarize installer on macOS
if [[ "$NOTARIZE" == "true" && "$(uname -s)" == "Darwin" ]]; then
    # Accept Warren-prefixed env vars in parallel to upstream Mullvad NOTARIZE_*.
    : "${NOTARIZE_KEYCHAIN:=${WARREN_NOTARIZE_KEYCHAIN:-}}"
    : "${NOTARIZE_KEYCHAIN_PROFILE:=${WARREN_NOTARIZE_KEYCHAIN_PROFILE:-}}"

    if [[ -z ${NOTARIZE_KEYCHAIN-} || -z ${NOTARIZE_KEYCHAIN_PROFILE-} ]]; then
        log_error "Neither NOTARIZE_KEYCHAIN/NOTARIZE_KEYCHAIN_PROFILE nor their WARREN_*"
        log_error "equivalents are set. Apple notarytool needs both to authenticate."
        exit 1
    fi

    log_info "Notarizing pkg"
    xcrun notarytool submit dist/*"$PRODUCT_VERSION"*.pkg \
        --keychain "$NOTARIZE_KEYCHAIN" \
        --keychain-profile "$NOTARIZE_KEYCHAIN_PROFILE" \
        --wait

    log_info "Stapling pkg"
    xcrun stapler staple dist/*"$PRODUCT_VERSION"*.pkg
fi

log_success "**********************************"
log_success ""
log_success " The build finished successfully! "
log_success " You have built:"
log_success ""
log_success " $PRODUCT_VERSION"
log_success ""
log_success "**********************************"
