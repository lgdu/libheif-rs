#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Functional checks only. Use the full Linux libheif build, including HEVC.
set -euo pipefail
cd "$(dirname "$0")/../.."
ref="$PWD/target/libheif-bench/install"
work="$PWD/target/alpha-oracle"
src=benchmarks/avif-gain
mkdir -p "$work/bin"
export LD_LIBRARY_PATH="$ref/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
python3 benchmarks/alpha/run.py --prefix "$ref" --output "$work/alpha-depth.csv"
cmp "$work/alpha-depth.csv" docs/alpha-depth.csv
cargo build --manifest-path "$src/Cargo.toml" --locked --offline --features encode \
    --bin decode-rust --bin alpha-hdr-fixtures --release --target-dir "$work/cargo"
install -m700 "$work/cargo/release/decode-rust" "$work/bin/"
"${CXX:-c++}" -std=c++17 -O2 -ffp-contract=off -pthread -Wall -Wextra \
    -I"$ref/include" "$src/decode.cc" -L"$ref/lib" -Wl,-rpath-link,"$LD_LIBRARY_PATH" \
    -lheif -o "$work/bin/decode-original"
python3 "$src/alpha-hdr.py" --work "$work" --output "$work/alpha-hdr.csv"
cargo build --manifest-path benchmarks/alpha/Cargo.toml --locked --offline \
    --bin gain-alpha --target-dir "$work"
"${CXX:-c++}" -std=c++17 -O2 -ffp-contract=off -pthread -Wall -Wextra \
    -I"$ref/include" benchmarks/heic-iso/reference.cc -L"$ref/lib" -Wl,-rpath-link,"$LD_LIBRARY_PATH" \
    -lheif -o "$work/bin/decode-heic"
python3 benchmarks/alpha/gain.py --work "$work" --output "$work/gain-alpha.csv"
cmp "$work/gain-alpha.csv" docs/gain-alpha.csv
python3 benchmarks/alpha/apple.py --prefix "$ref" --output "$work/gain-alpha-apple.csv"
