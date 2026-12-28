#!/bin/sh
# Prepares Ubuntu (x86_64) for firmware.sh, after setup.sh; needs root.
# ESP-IDF itself is downloaded by the build.
set -eu
TOOLCHAIN=1.100.0.0
export DEBIAN_FRONTEND=noninteractive
apt-get install -qy --no-install-recommends git unzip xz-utils make cmake ninja-build flex bison gperf \
    python3 python3-pip python3-venv libffi-dev libssl-dev libusb-1.0-0 libudev1 g++
export RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH="/opt/cargo/bin:$PATH"

# fetch URL SHA256: unpacks a program into the folder of cargo
fetch() {
    zip=$(mktemp)
    curl --proto '=https' --retry 5 -sSfL -o "$zip" "https://github.com/esp-rs/$1"
    echo "$2  $zip" | sha256sum -c -
    unzip -qo "$zip" -d /opt/cargo/bin
    rm "$zip"
}
fetch espup/releases/download/v0.19.0/espup-x86_64-unknown-linux-gnu.zip \
    e7ebeaa9085a9a4c0d4eedb6cd4d6e030d9a17c64c3534004f7b444dc5212a5e
fetch espflash/releases/download/v4.7.0/espflash-x86_64-unknown-linux-gnu.zip \
    8ab3bafeb212ccb1d7a9c422936b9bc86f8b00fe2731053ed8ab875c8d2f0c4d
chmod +x /opt/cargo/bin/espup /opt/cargo/bin/espflash
cargo install --locked ldproxy@0.3.5
espup install --targets esp32 --std --toolchain-version "$TOOLCHAIN" --export-file /opt/esp.sh
espflash --version
