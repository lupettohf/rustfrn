#!/bin/sh
# Builds server and client and packs them into dist/.
#   ci/programs.sh x86_64|arm64|armv7
set -eu
cd "$(dirname "$0")/.."
. ci/env.sh
case "$1" in
x86_64) target=x86_64-unknown-linux-gnu ;;
arm64) target=aarch64-unknown-linux-gnu ;;
armv7)
    target=armv7-unknown-linux-gnueabihf
    export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=arm-linux-gnueabihf-gcc
    export CC_armv7_unknown_linux_gnueabihf=arm-linux-gnueabihf-gcc
    export PKG_CONFIG_ALLOW_CROSS=1
    export PKG_CONFIG_LIBDIR=/usr/lib/arm-linux-gnueabihf/pkgconfig:/usr/share/pkgconfig
    ;;
*)
    echo "unknown machine: $1" >&2
    exit 1
    ;;
esac
cargo build --locked --release --target "$target" -p frn-server -p frn-client

name="frn-$(ci/version.sh)-linux-$1"
out="${CARGO_TARGET_DIR:-target}/$target/release"
rm -rf "dist/$name"
mkdir -p "dist/$name"
cp "$out/frn-server" "$out/frn-client" README.md "dist/$name/"
[ ! -f LICENSE ] || cp LICENSE "dist/$name/"
tar -C dist --owner=0 --group=0 -czf "dist/$name.tar.gz" "$name"
rm -r "dist/$name"
