#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
ref="$PWD/target/libheif-bench/install"
work="$PWD/target/alpha-oracle"
mkdir -p "$work/bin"
cargo build --manifest-path benchmarks/grid/Cargo.toml --locked --offline --target-dir "$work"
"${CXX:-c++}" -std=c++17 -O2 -Wall -Wextra -I"$ref/include" benchmarks/grid/reference.cc \
    -L"$ref/lib" -Wl,-rpath-link,"$ref/lib:${LD_LIBRARY_PATH:-}" -lheif -o "$work/bin/grid-original"
