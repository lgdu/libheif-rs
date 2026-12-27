#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux. Requires FFmpeg 7 with MP4 PCM, the libheif 1.23.7 reference build,
# default native encoder/decoder dependencies and a checkout with d65ffa2.
set -euo pipefail
cd "$(dirname "$0")/../../.."
d=$(realpath -m "${P141_WORK:-target/p141}")
ref=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
export P141_WORK="$d" LIBHEIF_PREFIX="$ref"
src=benchmarks/sequence/p141
mkdir -p "$d"
prev=$(mktemp -d "$d/baseline.XXXXXXXX")
git archive d65ffa2d2e4b9dcd6828684aa1a3dc1a39aa4c87 crates Cargo.toml Cargo.lock | tar -xC "$prev"
cargo build --release --locked --manifest-path "$prev/Cargo.toml" --target-dir "$d/previous" -p heif-capi -p heif-core
cargo build --release --locked --target-dir "$d/build" -p heif-capi -p heif-core -p heif-avif -p heif-heic -p heif-sequence -p heif-pixels
for i in previous build; do
    lib="$d/$i/release"
    ln -sfn libheif.so "$lib/libheif.so.1"
    args=()
    if [[ "$i" == build ]]; then args+=(--cfg current); fi
    rustc --edition=2024 -O -L dependency="$lib/deps" --extern heif_core="$lib/libheif_core.rlib" \
        "${args[@]}" "$src/long.rs" -o "$d/long-$i"
done
cc -O2 -Wall -I"$ref/include" "$src/client.c" -L"$ref/lib" \
    -Wl,-rpath-link,"$ref/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" -lheif -o "$d/client"
cc -O2 benchmarks/heic-iso/src/rss.c -o "$d/rss"
lib="$d/build/release"
args=()
for i in core sequence pixels avif heic; do args+=(--extern "heif_$i=$lib/libheif_$i.rlib"); done
rustc --edition=2024 -O -L dependency="$lib/deps" "${args[@]}" "$src/interop.rs" -o "$d/interop"
python3 "$src/interop.py"
python3 "$src/long.py"
