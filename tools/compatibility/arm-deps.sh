#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Debian 13. Build drop-in 8-bit variants with the same ABI as the dual-depth libraries.
set -euo pipefail
cd "$(dirname "$0")/../.."
root=$PWD/target/conditional-deps
case $1 in
    vvdec|vvenc|uvg266)
        VVC_WORK="$root/$1" bash benchmarks/sequence/build-vvc-deps.sh "$1"
        exit ;;
    aom)
        url=a/aom/aom_3.12.1.orig.tar.gz
        hash=40c929a41b2a59c24319a699c358351422829b3ae646de31b18cbabed0191962
        args=(-DCONFIG_AV1_HIGHBITDEPTH=0 -DBUILD_SHARED_LIBS=ON -DENABLE_TESTS=OFF
              -DENABLE_EXAMPLES=OFF -DENABLE_TOOLS=OFF -DAOM_TARGET_CPU=generic)
        source=src target=aom lib=libaom.so.3 ;;
    x265)
        url=x/x265/x265_4.1.orig.tar.xz
        hash=85abb8a850000bf693947459c42a666a3ecd6de10a2ac6b3c6647554b14d3270
        args=(-DENABLE_SHARED=ON -DENABLE_CLI=OFF -DENABLE_ASSEMBLY=OFF
              -DHIGH_BIT_DEPTH=OFF -DENABLE_LIBNUMA=OFF)
        source=src/source target=x265-shared lib=libx265.so.215 ;;
    *) exit 2 ;;
esac
mkdir -p "$root/$1/"{src,deps/lib}
cd "$root/$1"
curl -fsSL --retry 3 "https://deb.debian.org/debian/pool/main/$url" -o archive
echo "$hash  archive" | sha256sum -c -
tar xf archive -C src --strip-components=1
cmake -S "$source" -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_FLAGS_RELEASE="-O1 -DNDEBUG" \
    -DCMAKE_CXX_FLAGS_RELEASE="-O1 -DNDEBUG" "${args[@]}"
cmake --build build --target "$target" --parallel "${JOBS:-3}"
install -m755 "build/$lib" "deps/lib/$lib"
readelf -d "deps/lib/$lib" | grep -F "Library soname: [$lib]"
