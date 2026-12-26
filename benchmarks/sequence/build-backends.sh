#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux plugin oracle. Never substitute it for the P10 reference installation.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${BACKEND_WORK:-$PWD/target/decoder-backends}"
mkdir -p "$work"
work=$(cd "$work" && pwd)
src="$PWD/target/libheif-bench/libheif-1.23.7"
test -f "$src/tests/sequence_vfr_durations.cc" || bash benchmarks/libheif/build.sh
b="$work/oracle"
pkg-config --exists libavcodec libavutil aom dav1d libde265 x265
cmake -S "$src" -B "$b" -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=ON \
  -DWITH_REDUCED_VISIBILITY=OFF -DBUILD_DOCUMENTATION=OFF -DWITH_EXAMPLES=OFF \
  -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=OFF -DWITH_UNCOMPRESSED_CODEC=ON \
  -DWITH_LIBDE265=ON -DWITH_X265=ON -DWITH_DAV1D=ON -DWITH_AOM_ENCODER=ON \
  -DWITH_AOM_DECODER=ON -DWITH_LIBSHARPYUV=OFF -DWITH_X264=OFF \
  -DWITH_OpenH264_DECODER=OFF -DWITH_FFMPEG_DECODER=ON \
  -DFFMPEG_avcodec_INCLUDE_DIR="$(pkg-config --variable=includedir libavcodec)" \
  -DFFMPEG_avutil_INCLUDE_DIR="$(pkg-config --variable=includedir libavutil)" \
  -DFFMPEG_avcodec_LIBRARY="$(pkg-config --variable=libdir libavcodec)/libavcodec.so" \
  -DFFMPEG_avutil_LIBRARY="$(pkg-config --variable=libdir libavutil)/libavutil.so"
cmake --build "$b" --parallel "${JOBS:-3}" --target sequence_vfr_durations
(
  cd "$b/tests"
  LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" \
    ./sequence_vfr_durations -r junit -o "$work/upstream.xml"
)
"${CXX:-c++}" -O2 -std=c++20 -Wall -Wextra -I"$src/tests" -I"$b" -I"$src/libheif" \
  -I"$src/libheif/api" -I"$src/include" benchmarks/sequence/backend_reference.cc \
  "$b/tests/libtestframework.a" -L"$b/libheif" -Wl,--disable-new-dtags,-rpath,"$b/libheif" \
  -lheif -pthread -o "$work/backend-reference"
cargo build --manifest-path benchmarks/sequence/Cargo.toml --target-dir "$work/cargo" \
  --release --locked --features backends --bin backend-worker
install -m755 "$work/cargo/release/backend-worker" "$work/"
