#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux plugin oracle. Never substitute it for the P10 reference installation.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${JPEG_WORK:-$PWD/target/jpeg-interop}"
mkdir -p "$work"
work=$(cd "$work" && pwd)
src="$PWD/target/libheif-bench/libheif-1.23.7"
test -f "$src/tests/sequence_no_decoder_output.cc" || bash benchmarks/libheif/build.sh
b="$work/oracle"
pkg-config --exists libjpeg
bash benchmarks/sequence/configure-decoders.sh "$src" "$b" \
  -DWITH_JPEG_DECODER=ON -DWITH_JPEG_ENCODER=ON \
  -DJPEG_INCLUDE_DIR="$(pkg-config --variable=includedir libjpeg)" \
  -DJPEG_LIBRARY="$(pkg-config --variable=libdir libjpeg)/libjpeg.so"
cmake --build "$b" --parallel "${JOBS:-3}" --target sequence_no_decoder_output jpeg_coded_size
for name in sequence_no_decoder_output jpeg_coded_size; do
  LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" \
    "$b/tests/$name" -r junit -o "$work/$name.xml"
done
"${CXX:-c++}" -O2 -std=c++20 -Wall -Wextra -I"$src/tests" -I"$b" -I"$src/libheif" \
  -I"$src/libheif/api" -I"$src/include" benchmarks/sequence/jpeg_reference.cc \
  "$b/tests/libtestframework.a" -L"$b/libheif" -Wl,--disable-new-dtags,-rpath,"$b/libheif" \
  -lheif -pthread -o "$work/jpeg-reference"
cargo build --manifest-path benchmarks/sequence/Cargo.toml --target-dir "$work/cargo" \
  --release --locked --features jpeg --bin jpeg-worker
install -m755 "$work/cargo/release/jpeg-worker" "$work/"
