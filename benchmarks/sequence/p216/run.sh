#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Uses the P11 reference builds (or the combined conditional oracle).
set -euo pipefail
cd "$(dirname "$0")/../../.."
src=$PWD/benchmarks/sequence/p216
ref=$PWD/target/libheif-bench/libheif-1.23.7
out=$(realpath -m "${1:-target/p216}")
mkdir -p "$out"
work=$(mktemp -d "$out/codec.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
lib=$(realpath -m "${CARGO_TARGET_DIR:-target}/debug")
cargo build --locked --offline -p heif-core -p heif-pixels -p heif-avc -p heif-jpeg -p heif-j2k \
  --features heif-core/compression,heif-avc/ffmpeg,heif-jpeg/ffmpeg,heif-j2k/ffmpeg,heif-j2k/openjph
args=(-L "dependency=$lib")
for dir in "$lib/deps" "$lib"/build/*/*/out; do
    if [[ -d "$dir" ]]; then args+=(-L "dependency=$dir"); fi
done
for i in core pixels avc jpeg j2k; do args+=(--extern "heif_$i=$lib/libheif_$i.rlib"); done
rustc --edition=2024 "${args[@]}" "$src/make.rs" -o "$work/make"
export AVC_WORK=$(realpath "${AVC_WORK:-target/avc}")
export JPEG_WORK=$(realpath "${JPEG_WORK:-target/jpeg-interop}")
export J2K_WORK=$(realpath "${J2K_WORK:-target/j2k}")
export UNCOMPRESSED_WORK=$(realpath "${UNCOMPRESSED_WORK:-target/uncompressed}")
for client in read x264; do
    source="$src/read.cc"
    if [[ "$client" == x264 ]]; then source=crates/heif-avc/tests/x264_reference.cc; fi
    c++ -std=c++17 -O2 -I"$AVC_WORK/oracle" -I"$ref/libheif/api" -I"$ref/include" \
        "$source" -L"$AVC_WORK/oracle/libheif" -Wl,-rpath-link,"$AVC_WORK/oracle/libheif${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
        -lheif -o "$work/$client"
done
(cd "$work" && python3 "$src/compare.py" "$out/codecs.csv")
