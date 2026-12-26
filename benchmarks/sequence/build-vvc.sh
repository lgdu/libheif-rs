#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# After build-vvc-deps.sh, build an independent VVC-enabled libheif oracle.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${VVC_WORK:-$PWD/target/vvc}"
mkdir -p "$work/results"
work=$(cd "$work" && pwd)
deps="$work/deps"
export PKG_CONFIG_PATH="$deps/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export CMAKE_PREFIX_PATH="$deps${CMAKE_PREFIX_PATH:+:$CMAKE_PREFIX_PATH}"
export LD_LIBRARY_PATH="$deps/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
src="$PWD/target/libheif-bench/libheif-1.23.7"
test -f "$src/tests/sequence_vvc_decoder_latency.cc" || bash benchmarks/libheif/build.sh
b="$work/oracle"
pkg-config --print-errors --exists 'libvvdec >= 3' 'libvvenc >= 1.13' uvg266 'libavcodec >= 61.19' libavutil
bash benchmarks/sequence/configure-decoders.sh "$src" "$b" \
  -DWITH_VVDEC=ON -DWITH_VVENC=ON -DWITH_UVG266=ON \
  -DWITH_VVDEC_PLUGIN=OFF -DWITH_VVENC_PLUGIN=OFF -DWITH_UVG266_PLUGIN=OFF \
  -DCMAKE_CXX_FLAGS_RELEASE="-O1 -DNDEBUG"
cmake --build "$b" --parallel "${JOBS:-2}" --target heif
"${CXX:-c++}" -O2 -std=c++17 -Wall -Wextra -I"$b" -I"$src/libheif/api" -I"$src/include" \
  benchmarks/sequence/vvc_reference.cc -L"$b/libheif" -Wl,--disable-new-dtags,-rpath,"$b/libheif" \
  -lheif -o "$work/vvc-reference"
"$work/vvc-reference"
"$work/vvc-reference" latency "$work/latency.heif"
suites=(vvc_sps sequence_vvc_decoder_latency sequence_mixed_frame_size coded_picture_count)
cmake --build "$b" --parallel "${JOBS:-2}" --target "${suites[@]}"
for name in "${suites[@]}"; do
  (cd "$b/tests" && LD_LIBRARY_PATH="$b/libheif:$LD_LIBRARY_PATH" \
    "./$name" -r junit -o "$work/results/$name.xml")
done
target="${VVC_TARGET_DIR:-$work/cargo}"
cargo build --locked --release --manifest-path benchmarks/sequence/Cargo.toml \
  --target-dir "$target" --features vvc --bin vvc-worker
install -m755 "$target/release/vvc-worker" "$work/"
