#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
ref="${HEIF_PREFIX:-$PWD/target/libheif-bench/install}"
work="$PWD/target/heic-public"
mkdir -p "$work/bin"
cargo build --manifest-path benchmarks/heic-public/Cargo.toml --release \
    --locked --offline --target-dir "$work"
stage=$(mktemp -d "$work/build.XXXXXX")
trap 'rm -f "$stage/rust" "$stage/reference" "$stage/rss"; rmdir "$stage"' EXIT
cp "$work/release/heic-public" "$stage/rust"
"${CXX:-c++}" -std=c++17 -O2 -Wall -Wextra -I"$ref/include" benchmarks/heic-public/reference.cc \
    -L"$ref/lib" -Wl,--disable-new-dtags,-rpath,"$ref/lib" -Wl,-rpath-link,"$ref/lib:${LD_LIBRARY_PATH:-}" \
    -lheif -o "$stage/reference"
"${CC:-cc}" -O2 -Wall -Wextra benchmarks/heic-iso/src/rss.c -o "$stage/rss"
mv "$stage/rss" "$work/bin/rss"
mv "$stage/reference" "$work/bin/reference"
mv "$stage/rust" "$work/bin/rust"
