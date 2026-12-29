#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run against the unpacked Linux SDK in its new directory.
set -euo pipefail
cd "$(dirname "$0")/../.."
sdk=${1:?SDK directory}
out=${2:?test directory}
mkdir -p "$out/missing"
read -ra headers <<< "$(pkg-config --cflags x265)"
read -ra codecs <<< "$(pkg-config --libs x265 dav1d aom)"
compile=("${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Werror -pthread "${headers[@]}"
         -I"$sdk/include" benchmarks/c-api/p20_x265.c)
"${compile[@]}" -L"$sdk/lib" -lheif -ldl -o "$out/shared"
"${compile[@]}" "$sdk/lib/libheif.a" -L"$sdk/libde265-rs/lib" -lde265 \
    "${codecs[@]}" -lgcc_s -lm -ldl -o "$out/static"
export LD_LIBRARY_PATH="$sdk/lib:$sdk/libde265-rs/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
"$out/shared" shared "$out/shared.heic"
"$out/static" static "$out/static.heic"
cmp "$out/shared.heic" "$out/static.heic"

# An incompatible library with the right file name and no versioned API
# must not register a broken encoder or prevent HEIC decoding.
soname=$(readelf -dW "$out/static" | sed -nE 's/.*\[(libx265\.so\.[0-9]+)\].*/\1/p')
[[ "$soname" =~ ^libx265\.so\.[0-9]+$ ]]
"${CC:-cc}" -shared -fPIC -x c -o "$out/missing/$soname" - <<< 'int placeholder;'
LD_LIBRARY_PATH="$out/missing:$LD_LIBRARY_PATH" "$out/shared" missing "$out/shared.heic"
echo "x265 $soname: lazy lookup, concurrent queries, shared/static round trip and decode-only fallback passed"
