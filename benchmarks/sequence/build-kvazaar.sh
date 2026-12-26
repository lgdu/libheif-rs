#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build a local 8-bit Kvazaar shared library for the optional encoder and libheif.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${ALT_WORK:-$PWD/target/alt-encoders}"
mkdir -p "$work/deps"
cd "$work"
if [[ ! -f kvazaar.tar.gz ]]; then
  curl -fsSL --retry 3 https://codeload.github.com/ultravideo/kvazaar/tar.gz/refs/tags/v2.3.2 -o kvazaar.tar.gz.tmp
  mv kvazaar.tar.gz.tmp kvazaar.tar.gz
fi
echo "ddd0038696631ca5368d8e40efee36d2bbb805854b9b1dda8b12ea9b397ea951  kvazaar.tar.gz" | sha256sum -c -
mkdir -p kvazaar
tar xf kvazaar.tar.gz -C kvazaar --strip-components=1
cmake -S kvazaar -B kvazaar-build -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$PWD/deps" \
  -DCMAKE_INSTALL_LIBDIR=lib -DBUILD_SHARED_LIBS=ON -DBUILD_TESTS=OFF -DBUILD_KVAZAAR_BINARY=OFF
cmake --build kvazaar-build --target install --parallel "${JOBS:-2}"
