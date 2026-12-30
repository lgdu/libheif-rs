#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Public ICC inputs only. The local photo audit never runs on GitHub.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath "${C_API_WORK:-target/c-api}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
de=${DE265_PREFIX:-$work/de265}
export PKG_CONFIG_PATH="$de/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
export LD_LIBRARY_PATH="$de/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LIBRARY_PATH="$de/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
pkg-config --exact-version=1.1.3 libde265
scratch=$(mktemp -d "$work/display.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
export HEIF_P218_LAYERS_OUTPUT=$scratch HEIF_P219_COLOUR_OUTPUT=$scratch
export HEIF_P223_OUTPUT=$scratch/p223
mkdir "$HEIF_P223_OUTPUT"
cargo test --locked --offline -p heif-heic -p heif-avif --features encode --lib -- p218 p219_separate p223
cargo build --locked --offline -p heif-heic --lib
lib=$(realpath "${CARGO_TARGET_DIR:-target}/debug")
args=(-L "dependency=$lib" -L "dependency=$lib/deps")
for dir in "$lib"/build/*/*/out; do
    if [[ -d "$dir" ]]; then args+=(-L "dependency=$dir"); fi
done
rustc --edition=2024 -D warnings "${args[@]}" --extern "heif_heic=$lib/libheif_heic.rlib" \
  benchmarks/c-api/p218_device.rs -o "$scratch/runner"
python3 benchmarks/c-api/p218_devices.py --prefix "$prefix" --rust "$work/rust/libheif.so.1" \
  --runner "$scratch/runner" --layers "$scratch" --cache "${P218_PROFILES:-$work/device-profiles}" \
  --download --output "$work/p219"
python3 benchmarks/c-api/p219_colour.py --prefix "$prefix" --rust "$work/rust/libheif.so.1" \
  --layers "$scratch" --output "$work/p219"
python3 benchmarks/c-api/p223_layers.py --prefix "$prefix" --rust "$work/rust/libheif.so.1" \
  --layers "$HEIF_P223_OUTPUT" --output "$work/p22"
