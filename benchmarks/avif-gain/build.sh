#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
b=${GAIN_WORK:-"$PWD/target/avif-iso"}
up=${UPSTREAM:-"$PWD/target/de265-compare/upstream"}
ref="$up/checkout/target/libheif-bench/install"
src="$PWD/benchmarks/avif-gain"
mkdir -p "$b/bin"
export LD_LIBRARY_PATH="$ref/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
test "$(PKG_CONFIG_PATH="$ref/lib/pkgconfig" pkg-config --modversion libheif)" = 1.23.7
test "$(pkg-config --modversion aom)" = 3.12.1
test "$(pkg-config --modversion dav1d)" = 1.5.1

# Use distinct Cargo invocations to avoid enabling the libaom feature in
# the decode process. Both use the same heif-avif and dav1d sources.
flags=(--locked --offline --release --manifest-path "$src/Cargo.toml" --target-dir "$b/cargo")
cargo build "${flags[@]}" --bin decode-rust
cargo build "${flags[@]}" --bin encode-rust --bin alpha-hdr-fixtures --features encode
install -m700 "$b/cargo/release/"{decode-rust,encode-rust} "$b/bin/"
cc -std=c11 -O2 -Wall -Wextra benchmarks/heic-iso/src/rss.c -o "$b/bin/rss"
for step in encode decode; do
    source=reference.cc
    if [[ $step == decode ]]; then source=decode.cc; fi
    "${CXX:-c++}" -std=c++17 -O3 -ffp-contract=off -DNDEBUG -pthread -Wall -Wextra -pedantic \
        -I"$ref/include" "$src/$source" -L"$ref/lib" -Wl,-rpath-link,"$LD_LIBRARY_PATH" \
        -lheif -o "$b/bin/$step-original"
done
links=$(ldd "$b/bin/decode-rust")
if [[ $links != *libdav1d.so* || $links == *libaom.so* || $links == *"not found"* ]]; then
    echo "Unexpected Rust decoder linkage" >&2
    exit 1
fi
