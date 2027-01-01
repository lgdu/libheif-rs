#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run via native.sh p20 after reference and public. Do not overwrite the
# SharpYUV-off build used by the pinned historical regression panel.
set -euo pipefail
cd "$(dirname "$0")/../.."
src="$PWD/target/libheif-bench/libheif-1.23.7"
stage="${C_API_WORK:?}/p20"
reference="$stage/upstream"
prefix="$stage/rust"
pkg-config --exists libsharpyuv
cmake -S "$src" -B "$stage/cxx" -DCMAKE_CXX_FLAGS=-ffp-contract=off \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$reference" -DCMAKE_INSTALL_LIBDIR=lib \
  -DBUILD_SHARED_LIBS=ON -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF \
  -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=OFF \
  -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF -DWITH_X265=ON -DWITH_X265_PLUGIN=OFF \
  -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF -DWITH_AOM_ENCODER=ON -DWITH_AOM_ENCODER_PLUGIN=OFF \
  -DWITH_AOM_DECODER=OFF -DWITH_LIBSHARPYUV=ON -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF
cmake --build "$stage/cxx" --target heif --parallel "${JOBS:-4}"
cmake --install "$stage/cxx"
cmake -S . -B "$stage/build" -DCMAKE_BUILD_TYPE=Release -DLIBHEIF_SOURCE="$src" \
  -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib -DWITH_EXAMPLES=OFF \
  -DCARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cmake --build "$stage/build"
cmake --install "$stage/build"
lib="$prefix/lib/libheif.so.1"
if readelf -d "$lib" | grep -i libsharpyuv; then exit 1; fi
readelf -d "$reference/lib/libheif.so.1" | grep -i libsharpyuv
python3 benchmarks/c-api/p201_linkage.py --prefix "$prefix" --sharp --archive-plugin-data
cc -std=c11 -O2 -fPIC -DTEST_FILTERS -I"$reference/include" -L"$reference/lib" \
  benchmarks/c-api/client.c -lheif -ldl -lcrypto -pthread -lm -o "$stage/client"
args=(--sharp --check --work "$stage" --rust "$lib")
python3 benchmarks/c-api/filters.py "${args[@]}" --original "$reference/lib/libheif.so.1"
python3 benchmarks/c-api/encode.py "${args[@]}" --prefix "$reference" --jobs 2
python3 benchmarks/c-api/encode.py "${args[@]}" --prefix "$reference" --jobs 2 --public

# Use the same libavif source as the public corpus. The comparison writes
# all images to a temporary directory and records only visible-plane digests.
third="$stage/avif"
mkdir -p "$third/source"
rev=$(python3 -c 'import json; print(json.load(open("benchmarks/avif-gain/official.json"))["libavif"]["rev"])')
curl --retry 3 -fsSL "https://codeload.github.com/AOMediaCodec/libavif/tar.gz/$rev" -o "$third/source.tar.gz"
echo "c6b112db24b7df758b9cdfee53c96a38c528d5023dc8064b91be4ed4ce7a9e0a  $third/source.tar.gz" | sha256sum -c -
tar xzf "$third/source.tar.gz" --strip-components=1 -C "$third/source"
cmake -S "$third/source" -B "$third/build" -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_FLAGS=-ffp-contract=off \
  -DBUILD_SHARED_LIBS=OFF -DAVIF_LIBYUV=OFF -DAVIF_CODEC_AOM=OFF -DAVIF_CODEC_DAV1D=SYSTEM \
  -DAVIF_BUILD_APPS=OFF -DAVIF_BUILD_TESTS=OFF
# With shared libraries off this revision names the public archive target
# avif_static. Building only avif leaves just libavif_internal.a.
cmake --build "$third/build" --target avif_static --parallel "${JOBS:-4}"
test -s "$third/build/libavif.a"
python3 benchmarks/c-api/p202_grid.py --prefix "$reference" --rust "$lib" --avif "$third" \
  --output "$stage/p202-grid.csv"
cmp "$stage/p202-grid.csv" docs/p20/p202-grid.csv
python3 benchmarks/c-api/p202_icc.py --prefix "$reference" --rust "$lib" --output "$stage/p202-icc.csv"
cmp "$stage/p202-icc.csv" docs/p20/p202-icc.csv
python3 benchmarks/c-api/p20_presentation.py --prefix "$reference" --rust "$lib" --avif "$third" \
  --output "$stage/presentation.csv" --cards "$stage/display-cards.csv"
cmp "$stage/presentation.csv" docs/p20/presentation.csv
cmp "$stage/display-cards.csv" docs/p20/display-cards.csv
python3 benchmarks/c-api/p20_apple.py --prefix "$reference" --rust "$lib" --output "$stage/apple.csv"
cmp "$stage/apple.csv" docs/p20/apple.csv
python3 benchmarks/c-api/p20_pq.py --prefix "$reference" --rust "$lib" --avif "$third" \
  --output "$stage/pq.csv"
cmp "$stage/pq.csv" docs/p20/pq.csv
python3 benchmarks/c-api/p20_layers.py --prefix "$reference" --rust "$lib" --avif "$third" \
  --output "$stage/layers.csv"
cmp "$stage/layers.csv" docs/p20/layers.csv
python3 benchmarks/c-api/p20_rgb10.py --prefix "$reference" --rust "$lib" --avif "$third" \
  --output "$stage/rgb10.csv"
cmp "$stage/rgb10.csv" docs/p20/rgb10.csv
bash benchmarks/c-api/p235/external.sh "$reference" "$lib" "$third"
