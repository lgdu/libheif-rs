#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")"
: "${UPSTREAM:=$PWD/../../target/de265-compare/upstream}"
b=${GAIN_WORK:-"$PWD/../../target/gain-encode"}
mkdir -p "$b/bin"
ref="$UPSTREAM/checkout/target/libheif-bench/install"
de="$UPSTREAM/de265-install"
test "$(PKG_CONFIG_PATH="$ref/lib/pkgconfig" pkg-config --modversion libheif)" = 1.23.7
test "$(pkg-config --modversion x265)" = 4.1
# Build the decoder without the encode feature. Some system linkers
# otherwise retain libx265 and its C++ dependencies in the decode process.
cargo build --locked --offline --release --target-dir "$b/cargo" --bin encode-rust --bin decode-rust
cargo build --locked --offline --release --target-dir "$b/cargo" \
  --manifest-path ../heic-iso/src/Cargo.toml --bin rust
install -m700 "$b/cargo/release/encode-rust" "$b/bin/"
# Keep the previous feature set as an optional linkage control only.
install -m700 "$b/cargo/release/decode-rust" "$b/bin/decode-combined"
install -m700 "$b/cargo/release/rust" "$b/bin/decode-rust"
cc -O2 -std=c11 -Wall -Wextra ../heic-iso/src/rss.c -o "$b/bin/rss"
for step in encode decode; do
  src=reference.cc
  if [[ $step == decode ]]; then src=../heic-iso/reference.cc; fi
  "${CXX:-c++}" -std=c++17 -O3 -ffp-contract=off -DNDEBUG -pthread -Wall -Wextra -pedantic \
    -I"$ref/include" "$src" -L"$ref/lib" -Wl,-rpath-link,"$de/lib" -lheif -o "$b/bin/$step-original"
done
