#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Shared directories, C ABI candidates and Rust libraries for P22 Linux probes.
work=$(realpath -m "${C_API_WORK:-target/c-api}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
de=${DE265_PREFIX:-$work/de265}
export PKG_CONFIG_PATH="$de/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
export LD_LIBRARY_PATH="$de/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LIBRARY_PATH="$de/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
rust=$(realpath "${LIBHEIF_RUST:-$work/rust/libheif.so.1}")
mkdir -p "$work/p22"
run=$(mktemp -d "$work/interop.XXXXXXXX")
trap 'rm -rf -- "$run"' EXIT
mkdir "$run/rust"
ln -s "$rust" "$run/rust/libheif.so.1"
cargo build --locked -p heif-core -p heif-sequence -p heif-avif -p heif-heic -p heif-pixels -p heif-capi
lib=$(realpath "${CARGO_TARGET_DIR:-target}/debug")
args=(-L "dependency=$lib" -L "dependency=$lib/deps")
for path in "$lib"/build/*/*/out; do
    if [[ -d "$path" ]]; then args+=(-L "dependency=$path"); fi
done
for i in core sequence pixels avif heic; do args+=(--extern "heif_$i=$lib/libheif_$i.rlib"); done
