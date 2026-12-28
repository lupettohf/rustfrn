#!/bin/sh
# Builds the firmware. One program for all boards and both bands.
#   ./build.sh          build; the files end up in out/
#   ./build.sh flash    build and write to the board on the USB port
#
# Settings and the factory's description of the board are kept: nothing
# writes to the region from 0x9000 to 0xdfff.
set -e
cd "$(dirname "$0")"
[ ! -f ../_esp/env.sh ] || . ../_esp/env.sh
export CARGO_TARGET_DIR=$PWD/target
cargo build --locked --release
T=target/xtensa-esp32-espidf/release
mkdir -p out
espflash save-image --chip esp32 --flash-size 4mb --partition-table partitions.csv "$T/frn-kv4p" out/frn-kv4p.bin
cp "$T/bootloader.bin" out/bootloader.bin
espflash partition-table --to-binary -o out/partitions.bin partitions.csv
ls -l out
[ "$1" != flash ] || espflash flash --chip esp32 --flash-size 4mb --bootloader out/bootloader.bin \
    --partition-table partitions.csv --erase-parts otadata --monitor "$T/frn-kv4p"
