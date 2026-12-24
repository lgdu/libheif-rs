#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
ref="$PWD/target/libheif-bench/install"
work="$PWD/target/alpha-oracle"
mkdir -p "$work/bin"
cargo build --manifest-path benchmarks/grid/Cargo.toml --locked --offline --target-dir "$work"
# Overlay and grid suites share this worker. Publish it only after linking
# so another local build cannot interrupt a running cross-read.
probe=$(mktemp "$work/bin/grid-original.XXXXXXXX")
trap 'rm -f "$probe"' EXIT
"${CXX:-c++}" -std=c++17 -O2 -Wall -Wextra -I"$ref/include" benchmarks/grid/reference.cc \
    -L"$ref/lib" -Wl,-rpath-link,"$ref/lib:${LD_LIBRARY_PATH:-}" -lheif -o "$probe"
mv "$probe" "$work/bin/grid-original"
"${CXX:-c++}" -std=c++17 -O2 -ffp-contract=off -pthread -Wall -Wextra \
    -I"$ref/include" benchmarks/heic-hdr/reference.cc -L"$ref/lib" \
    -Wl,-rpath-link,"$ref/lib:${LD_LIBRARY_PATH:-}" -lheif -o "$work/bin/decode-apple"
