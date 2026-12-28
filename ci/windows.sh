#!/bin/sh
# Tests, builds and packs the programs on Windows, in the shell of Git.
set -eu
cd "$(dirname "$0")/.."
rust=$(sed -n 's/^RUST=//p' ci/setup.sh)
target=x86_64-pc-windows-msvc
rustup toolchain install "$rust" --profile minimal -c clippy -t "$target" --no-self-update
export RUSTUP_TOOLCHAIN="$rust" CARGO_BUILD_TARGET="$target"
# Without the C library of Visual Studio as a separate installation.
export RUSTFLAGS="-C target-feature=+crt-static"
programs="-p frn-server -p frn-client"
# shellcheck disable=SC2086
{
    cargo clippy --locked -p frn-common -p frn-web $programs --all-targets -- -D warnings
    cargo test --locked -p frn-common -p frn-web $programs
    cargo build --locked --release $programs
}

name="frn-$(ci/version.sh)-windows-x86_64"
rm -rf "dist/$name" "dist/$name.zip"
mkdir -p "dist/$name"
cp "target/$target/release/"frn-*.exe ci/windows/*.cmd README.md LICENSE "dist/$name/"
"dist/$name/frn-client.exe" version
(cd dist && 7z a -tzip "$name.zip" "$name")
rm -r "dist/$name"
