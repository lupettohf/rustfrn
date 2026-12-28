#!/bin/sh
# Everything that has to be right before a change goes in.
set -eu
cd "$(dirname "$0")/.."
. ci/env.sh
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
