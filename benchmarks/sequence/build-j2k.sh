#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${J2K_WORK:-$PWD/target/j2k}"
mkdir -p "$work"
work=$(cd "$work" && pwd)
src="$PWD/target/libheif-bench/libheif-1.23.7"
test -f "$src/tests/jpeg2000.cc" || bash benchmarks/libheif/build.sh
b="$work/oracle"
pkg-config --exists 'libopenjp2 >= 2.5' 'openjph >= 0.12' 'libavcodec >= 61'
bash benchmarks/sequence/configure-decoders.sh "$src" "$b" \
  -DWITH_OpenJPEG_DECODER=ON -DWITH_OpenJPEG_ENCODER=ON -DWITH_OPENJPH_ENCODER=ON \
  -DWITH_OpenJPEG_DECODER_PLUGIN=OFF -DWITH_OpenJPEG_ENCODER_PLUGIN=OFF -DWITH_OPENJPH_ENCODER_PLUGIN=OFF
suites=(jpeg2000 encode_htj2k encode_jpeg2000 jpeg2000_openjpeg_grid_limit jpeg2000_signed_components)
cmake --build "$b" --parallel "${JOBS:-3}" --target "${suites[@]}"
mkdir -p "$work/results"
for name in "${suites[@]}"; do
  (cd "$b/tests" && LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" "./$name" -r junit -o "$work/results/$name.xml")
done
"${CXX:-c++}" -O2 -std=c++17 -Wall -Wextra -I"$b" -I"$src/libheif/api" -I"$src/include" \
  benchmarks/sequence/j2k_reference.cc -L"$b/libheif" -Wl,--disable-new-dtags,-rpath,"$b/libheif" \
  -lheif -o "$work/j2k-reference"
target="${J2K_TARGET_DIR:-$work/cargo}"
cargo build --locked --release --manifest-path benchmarks/sequence/Cargo.toml \
  --target-dir "$target" --features j2k --bin j2k-worker
install -m755 "$target/release/j2k-worker" "$work/"
