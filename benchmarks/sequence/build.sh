#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
ref="${HEIF_PREFIX:-$PWD/target/libheif-bench/install}"
work="${SEQUENCE_WORK:-$PWD/target/sequence-interop}"
mkdir -p "$work"
test "$(PKG_CONFIG_PATH="$ref/lib/pkgconfig" pkg-config --modversion libheif)" = 1.23.7
cargo build --manifest-path benchmarks/sequence/Cargo.toml --release \
    --locked --offline --target-dir "$work/cargo"
install -m755 "$work/cargo/release/sequence-interop" "$work/rust"
"${CXX:-c++}" -std=c++17 -O2 -Wall -Wextra -I"$ref/include" benchmarks/sequence/reference.cc \
    -L"$ref/lib" -Wl,--disable-new-dtags,-rpath,"$ref/lib" -Wl,-rpath-link,"$ref/lib:${LD_LIBRARY_PATH:-}" \
    -lheif -o "$work/reference"
