#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Standalone optional decoder, built separately from the WebCodecs bridge.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=${WEB_WORK:-target/webcodecs}
archive=${DE265_RS_SOURCE_ARCHIVE:?Supply the libde265-rs v0.1.2 release source archive}
echo "a41c473ed8d1bc76129a64f41fc9068251f5974214fe7a77a97cf99e0cc0bd4c  $archive" | sha256sum -c -
mkdir -p "$work"
work=$(cd "$work" && pwd -P)
build=$(mktemp -d "$work/decoder-XXXXXX")
trap 'rm -rf -- "$build"' EXIT
tar -xzf "$archive" -C "$build"
# The four crates only depend on each other in this configuration. Compile
# from relative paths so that temporary names cannot affect package IDs or
# appear in embedded diagnostics.
ln -s "$PWD/crates" "$build/heif"
(
  cd "$build"
  target=(--target wasm32-unknown-unknown -O -C overflow-checks=yes -C strip=symbols -L dependency=.
          "--remap-path-prefix=$build=heif-software")
  vendor=libde265-rs-0.1.2/crates
  rustc "${target[@]}" --crate-type rlib --crate-name de265_simd --edition=2021 \
    "$vendor/de265-simd/src/lib.rs"
  rustc "${target[@]}" --crate-type rlib --crate-name de265_core --edition=2021 \
    --extern de265_simd=libde265_simd.rlib "$vendor/de265-core/src/lib.rs"
  rustc "${target[@]}" --crate-type rlib --crate-name heif_core --edition=2024 \
    heif/heif-core/src/lib.rs
  rustc "${target[@]}" --crate-type rlib --crate-name heif_pixels --edition=2024 \
    --extern heif_core=libheif_core.rlib heif/heif-pixels/src/lib.rs
  rustc "${target[@]}" --crate-type cdylib -C link-arg=--import-memory --crate-name heif_software --edition=2024 \
    --extern heif_core=libheif_core.rlib --extern heif_pixels=libheif_pixels.rlib \
    --extern de265_core=libde265_core.rlib heif/heif-webcodecs/src/software.rs
)
install -m644 "$build/heif_software.wasm" "$work/"
install -m644 crates/heif-webcodecs/webcodecs.mjs "$work/"
