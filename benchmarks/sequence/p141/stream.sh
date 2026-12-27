#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after benchmarks/c-api/check.sh. Set LIBHEIF_RUST to test another build.
set -euo pipefail
cd "$(dirname "$0")/../../.."
src="$PWD/benchmarks/sequence/p141"
work=$(realpath -m "${C_API_WORK:-target/c-api}")
lib=$(realpath -m "${CARGO_TARGET_DIR:-target}/debug")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
rust=$(realpath "${LIBHEIF_RUST:-$work/rust/libheif.so.1}")
mkdir -p "$work/stream"
cargo build --locked -p heif-capi -p heif-core -p heif-sequence -p heif-avif -p heif-heic -p heif-pixels
args=()
for i in core sequence pixels avif heic; do args+=(--extern "heif_$i=$lib/libheif_$i.rlib"); done
rustc --edition=2024 -L dependency="$lib/deps" "${args[@]}" "$src/interop.rs" -o "$work/stream/interop"
for name in client plugin; do
    source="$src/client.c"
    if [[ "$name" == plugin ]]; then source=benchmarks/c-api/p141b_plugin.c; fi
    cc -std=c11 -O2 -Wall -I"$prefix/include" "$source" -L"$prefix/lib" \
        -Wl,-rpath-link,"$prefix/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" -lheif -ldl -o "$work/stream/$name"
done
for tag in original rust; do
    mkdir -p "$work/stream/$tag"
    so="$prefix/lib/libheif.so.1"
    if [[ "$tag" == rust ]]; then so="$rust"; fi
    ln -sfn "$so" "$work/stream/$tag/libheif.so.1"
done
(cd "$work/stream" && python3 "$src/stream.py")
