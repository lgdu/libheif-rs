#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
b=${GAIN_WORK:-"$PWD/target/avif-iso"}
up=${UPSTREAM:-"$PWD/target/de265-compare/upstream"}
ref="$up/checkout/target/libheif-bench/install"
src="$PWD/benchmarks/avif-gain"
mkdir -p "$b/bin"
cargo build --locked --offline --release --manifest-path "$src/Cargo.toml" \
    --target-dir "$b/cargo" --bin official-rust
install -m700 "$b/cargo/release/official-rust" "$b/bin/"
"${CXX:-c++}" -std=c++17 -O3 -DNDEBUG -Wall -Wextra -pedantic -I"$ref/include" \
    "$src/official.cc" -L"$ref/lib" -Wl,-rpath-link,"$ref/lib:${LD_LIBRARY_PATH:-}" \
    -lheif -o "$b/bin/official-original"
