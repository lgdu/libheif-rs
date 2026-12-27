#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux, GNU ld. Reuse the Catch2 test objects of the pinned upstream build.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath "${UNCOMPRESSED_WORK:-target/uncompressed}")
b="$work/oracle"
src="$PWD/target/libheif-bench/libheif-1.23.7"
fixtures="$work/fixtures"
mkdir -p "$fixtures"
"${CXX:-c++}" -std=c++20 -O2 -Wall -Wextra -I"$b" -I"$src/libheif/api" -I"$src/include" \
  -c benchmarks/sequence/uncompressed_capture.cc -o "$work/capture.o"
suites=(tile_data_fetch tile_range_overflow idat_tiled grid_tile_mismatch grid_wide_alpha block_pixel_overpacked mixed_chroma_depth_overflow
        mixed_chroma_depth_colorconv mixed_chroma_depth_encode mixed_interleave_bit_depth
        alpha_composite_depth_mismatch wide_component_colorconv)
if [[ ${1:-} == --prepare ]]; then
  extra=(uncompressed_bayer_depth_conversion uncompressed_mixed_rgb_depth_to_sdr component_descriptions)
  cmake --build "$b" --parallel "${JOBS:-3}" --target "${suites[@]/#/uncompressed_}" "${extra[@]}"
  for name in "${extra[@]}"; do
    (cd "$b/tests" && LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" "./$name")
  done
fi
for name in "${suites[@]}"; do
  t="uncompressed_$name"
  dir="$fixtures/$name"
  mkdir -p "$dir"
  "${CXX:-c++}" -o "$work/capture" "$b/tests/CMakeFiles/$t.dir/$t.cc.o" \
    "$work/capture.o" "$b/tests/libtestframework.a" -L"$b/libheif" -lheif -pthread \
    -Wl,--wrap=heif_context_read_from_memory_without_copy
  (cd "$dir" && LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" "$work/capture")
done
cp "$b/tests/libheif_test_output"/{bayer_8bit,bayer_12bit,cpat_rggb,mixed_rgb_*}.heif "$fixtures/"
"${CXX:-c++}" -O2 -std=c++20 -Wall -Wextra -I"$b" -I"$src/libheif/api" -I"$src/include" \
  benchmarks/sequence/uncompressed_colors.cc -L"$b/libheif" -lheif -o "$work/colors"
(cd "$fixtures" && LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" "$work/colors")
