#!/bin/sh
# Puts the web flasher together in site/.
#   ci/site.sh frn-kv4p-VERSION.tar.gz
# The page brings its own copy of everything: a browser may not fetch the
# files of a release from another site.
set -eu
TOOLS=10.5.2
SHA512=8b9aac1efd5b9eb6fff6098a10deea21a0d330e332e8e72dae01555d2b6b536b3bf5ead8d99ec82b276f78d9347838504daadfc32478797b29394205ea461ac2
firmware=$(realpath "$1")
cd "$(dirname "$0")/.."
rm -rf site
mkdir -p site/firmware site/esp-web-tools
cp flasher/* site/
tar -xzf "$firmware" -C site/firmware
tgz=$(mktemp)
curl --proto '=https' --retry 5 -sSfL -o "$tgz" "https://registry.npmjs.org/esp-web-tools/-/esp-web-tools-$TOOLS.tgz"
echo "$SHA512  $tgz" | sha512sum -c -
tar -xzf "$tgz" -C site/esp-web-tools --strip-components=3 package/dist/web
tar -xzf "$tgz" -C site/esp-web-tools --strip-components=1 package/LICENSE
rm "$tgz"
