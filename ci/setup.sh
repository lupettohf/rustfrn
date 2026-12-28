#!/bin/sh
# Prepares Ubuntu for programs.sh and test.sh; needs root.
#   ci/setup.sh [arm]     arm: also for 32-bit ARM, on a 64-bit ARM machine
set -eu
RUST=1.101.0
export DEBIAN_FRONTEND=noninteractive
packages="ca-certificates curl gcc libc6-dev pkg-config libasound2-dev"
if [ "${1:-}" = arm ]; then
    dpkg --add-architecture armhf
    packages="$packages gcc-arm-linux-gnueabihf libc6-dev-armhf-cross libasound2-dev:armhf"
fi
apt-get update -q
# shellcheck disable=SC2086
apt-get install -qy --no-install-recommends $packages

# Not below HOME: in a container GitHub sets one that is not root's own.
export RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo RUSTUP_INIT_SKIP_SUDO_CHECK=yes
curl --proto '=https' --retry 5 -sSf https://sh.rustup.rs |
    sh -s -- -y --no-modify-path --profile minimal -c clippy --default-toolchain "$RUST"
[ "${1:-}" != arm ] || /opt/cargo/bin/rustup target add armv7-unknown-linux-gnueabihf
