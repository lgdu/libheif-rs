#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# After native.sh reference and clients. Pass --gst for the native playbin probe.
set -euo pipefail
cd "$(dirname "$0")/../../.."
src="$PWD/benchmarks/sequence/p215"
work=$(realpath -m "${C_API_WORK:-target/c-api}")
lib=$(realpath -m "${CARGO_TARGET_DIR:-target}/debug")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
rust=$(realpath "${LIBHEIF_RUST:-$work/rust/libheif.so.1}")
mkdir -p "$work/p219"
run=$(mktemp -d "$work/animation.XXXXXXXX")
trap 'rm -rf "$run"' EXIT
mkdir "$run/rust"
ln -s "$rust" "$run/rust/libheif.so.1"
cargo build --locked -p heif-capi -p heif-core -p heif-sequence -p heif-avif -p heif-heic -p heif-pixels
args=(-L "dependency=$lib")
for path in "$lib/deps" "$lib"/build/*/*/out; do
    if [[ -d "$path" ]]; then args+=(-L "dependency=$path"); fi
done
for i in core sequence pixels avif heic; do args+=(--extern "heif_$i=$lib/libheif_$i.rlib"); done
rustc --edition=2024 "${args[@]}" "$src/check.rs" -o "$run/check"
for client in ref plugin; do
    file="$src/reference.c"
    if [[ "$client" == plugin ]]; then file=benchmarks/c-api/p141d_alpha.c; fi
    cc -std=c11 -Wall -Wextra -Werror -Wno-unused-function -O2 -I"$prefix/include" "$file" \
        -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" -lheif -ldl -o "$run/$client"
done
(cd "$run" && ./check && python3 "$src/interop.py" "$prefix/lib" "$run/rust" "$work/p219" "$@")
