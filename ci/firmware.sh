#!/bin/sh
# Builds the firmware and packs it into dist/, with the description the web
# flasher reads.
set -eu
cd "$(dirname "$0")/.."
. ci/env.sh
[ ! -f /opt/esp.sh ] || . /opt/esp.sh
version=$(ci/version.sh)
firmware/build.sh
mkdir -p dist
cd firmware/out
# An empty choice of the program to start. Everything else on the board,
# above all the factory's description at 0x9000, stays as it is.
head -c 8192 /dev/zero | tr '\0' '\377' > otadata.bin
cat > manifest.json <<J
{
  "name": "FRN for KV4P HT",
  "version": "$version",
  "new_install_prompt_erase": true,
  "new_install_improv_wait_time": 0,
  "builds": [{
    "chipFamily": "ESP32",
    "parts": [
      { "path": "bootloader.bin", "offset": 4096 },
      { "path": "partitions.bin", "offset": 32768 },
      { "path": "otadata.bin", "offset": 57344 },
      { "path": "frn-kv4p.bin", "offset": 65536 }
    ]
  }]
}
J
tar --owner=0 --group=0 -czf "../../dist/frn-kv4p-$version.tar.gz" bootloader.bin partitions.bin otadata.bin frn-kv4p.bin manifest.json
cp frn-kv4p.bin "../../dist/frn-kv4p-$version-update.bin"
