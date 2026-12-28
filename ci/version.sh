#!/bin/sh
# Prints the version. With a tag such as v1.2.3 it fails if the programs or
# the firmware have another one.
set -eu
cd "$(dirname "$0")/.."
of() { sed -n 's/^version = "\(.*\)"$/\1/p' "$1" | head -n 1; }
programs=$(of Cargo.toml)
firmware=$(of firmware/Cargo.toml)
if [ "$programs" != "$firmware" ] || [ "${1:-v$programs}" != "v$programs" ]; then
    echo "The versions differ: Cargo.toml $programs, firmware/Cargo.toml $firmware, tag ${1:-none}" >&2
    exit 1
fi
echo "$programs"
