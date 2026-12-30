#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Standalone comparison only. The supported release stays on 3.3.0.
set -euo pipefail
cd "$(dirname "$0")/../.."
probe=$PWD/tools/compatibility/vvc_neon.py
work=${VVC_PREVIEW:-$PWD/target/conditional-deps/preview}
mkdir -p "$work"
cd "$work"
rev=87e001ab2f0620798143982fb32032834e5c8cd4
if [[ ! -f vvdec-head.tar.gz ]]; then
    curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 \
        "https://codeload.github.com/fraunhoferhhi/vvdec/tar.gz/$rev" -o vvdec-head.tar.gz
fi
echo "decd99b2374852b8643d7e66f029b0c12f25457328e6b52f8eedfe7d3ec7b39a  vvdec-head.tar.gz" | sha256sum -c -
mkdir -p vvdec
tar xf vvdec-head.tar.gz -C vvdec --strip-components=1
cmake -S vvdec -B vvdec-build -DCMAKE_INSTALL_PREFIX="$PWD/deps" -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON -DCMAKE_CXX_FLAGS_RELEASE="-O2 -DNDEBUG" \
    -DVVDEC_INSTALL_VVDECAPP=ON -DVVDEC_ENABLE_WERROR=OFF -DVVDEC_ENABLE_LINK_TIME_OPT=OFF
cmake --build vvdec-build --target install --parallel "${JOBS:-3}"
test -x deps/bin/vvdecapp
test -f deps/lib/libvvdec.so.3
printf '%s\n' "$rev" > deps/revision
# Keep a separately linked, diagnostic-only copy outside the normal libdir.
if [[ $(uname -m) == aarch64 ]]; then
    python3 "$probe" instrument
    cmake --build vvdec-build --target vvdec --parallel "${JOBS:-3}"
    cp -L vvdec/lib/release-shared/libvvdec.so deps/diagnostic/libvvdec.so.3
    ! cmp -s deps/diagnostic/libvvdec.so.3 deps/lib/libvvdec.so.3 || exit 1
fi
