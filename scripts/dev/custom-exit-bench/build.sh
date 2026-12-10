#!/bin/bash
# Runs inside a throwaway Linux container (see README.md): builds the engine
# CLI (`warrenguard serve`) at the checked-out engine commit, and the daemon
# and its CLI for the beta product environment.
set -euo pipefail
apt-get update -qq
apt-get install -y -qq libdbus-1-dev clang libmnl-dev libnftnl-dev protobuf-compiler pkg-config >/dev/null
cd /src/warrenguard
CARGO_TARGET_DIR=/target/wg cargo build --locked -p warrenguard-cli
cd /src/warren-app
WARREN_PRODUCT_ENV=beta CARGO_TARGET_DIR=/target/app cargo build --locked -p mullvad-daemon -p mullvad-cli --bin warren-daemon --bin warren
