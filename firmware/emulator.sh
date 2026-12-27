#!/bin/sh
# Builds the firmware for Espressif's emulator, with a network card instead of
# Wi-Fi, and writes the image of the whole flash memory to $1.
set -e
cd "$(dirname "$0")"
[ ! -f ../_esp/env.sh ] || . ../_esp/env.sh
export CARGO_TARGET_DIR=$PWD/target/emulator ESP_IDF_SDKCONFIG_DEFAULTS="$PWD/sdkconfig.defaults;$PWD/emulator.defaults"
cargo build --release --features emulator
T=$CARGO_TARGET_DIR/xtensa-esp32-espidf/release
espflash save-image --chip esp32 --flash-size 4mb --merge --bootloader "$T/bootloader.bin" \
    --partition-table partitions.csv "$T/frn-kv4p" "$1"
