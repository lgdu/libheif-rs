#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Separate AV1/HEVC reference plugins, with no change to the baseline build.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${ALT_WORK:-$PWD/target/alt-encoders}"
mkdir -p "$work/results"
work=$(cd "$work" && pwd)
deps="$work/deps"
multi=$(cc -print-multiarch 2>/dev/null || cc -dumpmachine)
export PKG_CONFIG_PATH="$deps/lib/pkgconfig:$deps/usr/lib/$multi/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export CMAKE_PREFIX_PATH="$deps:$deps/usr${CMAKE_PREFIX_PATH:+:$CMAKE_PREFIX_PATH}"
export CPLUS_INCLUDE_PATH="$deps/include:$deps/usr/include${CPLUS_INCLUDE_PATH:+:$CPLUS_INCLUDE_PATH}"
export LD_LIBRARY_PATH="$deps/lib:$deps/usr/lib/$multi${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
src="$PWD/target/libheif-bench/libheif-1.23.7"
test -f "$src/tests/sequence_mixed_frame_size.cc" || bash benchmarks/libheif/build.sh
b="$work/oracle"
pkg-config --print-errors --exists rav1e SvtAv1Enc kvazaar
bash benchmarks/sequence/configure-decoders.sh "$src" "$b" \
  -DWITH_RAV1E=ON -DWITH_KVAZAAR=ON -DWITH_SvtEnc=ON \
  -DWITH_RAV1E_PLUGIN=OFF -DWITH_KVAZAAR_PLUGIN=OFF -DWITH_SvtEnc_PLUGIN=OFF \
  -DCMAKE_CXX_FLAGS_RELEASE="-O0 -DNDEBUG"
cmake --build "$b" --parallel "${JOBS:-2}" --target heif
"${CXX:-c++}" -O2 -std=c++17 -Wall -Wextra -I"$b" -I"$src/libheif/api" -I"$src/include" \
  benchmarks/sequence/alt_reference.cc -L"$b/libheif" -Wl,--disable-new-dtags,-rpath,"$b/libheif" \
  -lheif -o "$work/alt-reference"
"$work/alt-reference"
suites=(sequence_mixed_frame_size sequence_mixed_bit_depth sequence_null_options)
cmake --build "$b" --parallel "${JOBS:-2}" --target "${suites[@]}" encode
for name in "${suites[@]}"; do
  (cd "$b/tests" && LD_LIBRARY_PATH="$b/libheif:$LD_LIBRARY_PATH" \
    "./$name" -r junit -o "$work/results/$name.xml")
done
(cd "$b/tests" && LD_LIBRARY_PATH="$b/libheif:$LD_LIBRARY_PATH" \
  ./encode "kvazaar encodes monochrome images" -r junit -o "$work/results/kvazaar_monochrome.xml")
target="${ALT_TARGET_DIR:-$work/cargo}"
cargo build --locked --release --manifest-path benchmarks/sequence/Cargo.toml \
  --target-dir "$target" --features alt --bin alt-worker
install -m755 "$target/release/alt-worker" "$work/"
