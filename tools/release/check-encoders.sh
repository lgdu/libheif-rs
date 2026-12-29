#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run against the unpacked Linux SDK in its new directory.
set -euo pipefail
cd "$(dirname "$0")/../.."
sdk=${1:?SDK directory}
out=${2:?test directory}
mkdir -p "$out/missing-x265" "$out/missing-aom"
read -ra headers <<< "$(pkg-config --cflags x265)"
read -ra codecs <<< "$(pkg-config --libs x265 dav1d aom)"
compile=("${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Werror -pthread "${headers[@]}"
         -I"$sdk/include" benchmarks/c-api/p20_encoders.c)
"${compile[@]}" -L"$sdk/lib" -lheif -ldl -o "$out/shared"
"${compile[@]}" "$sdk/lib/libheif.a" -L"$sdk/libde265-rs/lib" -lde265 \
    "${codecs[@]}" -lgcc_s -lm -ldl -o "$out/static"
export LD_LIBRARY_PATH="$sdk/lib:$sdk/libde265-rs/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
soname() {
    readelf -dW "$out/static" | sed -nE "s/.*\\[($1\\.so\\.[0-9]+)\\].*/\\1/p"
}
x265=$(soname libx265)
aom=$(soname libaom)
[[ "$x265" =~ ^libx265\.so\.[0-9]+$ && "$aom" =~ ^libaom\.so\.[0-9]+$ ]]
for name in x265 aom; do
    lib=$x265
    ext=heic
    if [[ $name == aom ]]; then lib=$aom; ext=avif; fi
    "$out/shared" shared "$name" "$out/shared.$ext" "$aom"
    "$out/static" static "$name" "$out/static.$ext" "$aom"
    cmp "$out/shared.$ext" "$out/static.$ext"
    if [[ $name == aom ]]; then
        "$out/shared" shared aom "$out/shared-lossless.avif" "$aom" lossless
        "$out/static" static aom "$out/static-lossless.avif" "$aom" lossless
        cmp "$out/shared-lossless.avif" "$out/static-lossless.avif"
    fi
    # A library with the expected file name and incomplete API must
    # leave the other encoder and both decoders available.
    "${CC:-cc}" -shared -fPIC -x c -o "$out/missing-$name/$lib" - <<< 'int placeholder;'
    LD_LIBRARY_PATH="$out/missing-$name:$LD_LIBRARY_PATH" \
        "$out/shared" missing "$name" "$out/shared.$ext" "$aom"
    echo "$lib lazy lookup, concurrent queries, shared/static round trip and decode-only fallback passed"
done
