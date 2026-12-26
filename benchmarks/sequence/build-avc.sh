#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build a separate AVC-enabled libheif. Do not change the pinned default oracles.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${AVC_WORK:-$PWD/target/avc}"
mkdir -p "$work/results"
work=$(cd "$work" && pwd)
src="$PWD/target/libheif-bench/libheif-1.23.7"
test -f "$src/tests/avc_box.cc" || bash benchmarks/libheif/build.sh
b="$work/oracle"
pkg-config --exists x264 openh264 libavcodec libavutil
bash benchmarks/sequence/configure-decoders.sh "$src" "$b" \
  -DWITH_X264=ON -DWITH_X264_PLUGIN=OFF \
  -DWITH_OpenH264_DECODER=ON -DWITH_OpenH264_DECODER_PLUGIN=OFF
cmake --build "$b" --parallel "${JOBS:-3}" --target avc_box
(cd "$b/tests" && LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" \
  ./avc_box -r junit -o "$work/results/avc_box.xml")
"${CXX:-c++}" -O2 -std=c++17 -Wall -Wextra -I"$b" -I"$src/libheif/api" -I"$src/include" \
  benchmarks/sequence/avc_reference.cc -L"$b/libheif" -Wl,--disable-new-dtags,-rpath,"$b/libheif" \
  -lheif -o "$work/avc-reference"
"$work/avc-reference"
target="${AVC_TARGET_DIR:-$work/cargo}"
cargo build --locked --release --manifest-path benchmarks/sequence/Cargo.toml \
  --target-dir "$target" --features avc --bin avc-worker
install -m755 "$target/release/avc-worker" "$work/"
