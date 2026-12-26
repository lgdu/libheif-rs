#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux, GNU ld. Use the two plugin configurations built by build-j2k.sh
# and build-avc.sh. Only relink test executables, never the library.
set -euo pipefail
cd "$(dirname "$0")/../.."
src="$PWD/target/libheif-bench/libheif-1.23.7"
work=${CODEC_TEST_WORK:-"$PWD/target/codec-tests"}
mkdir -p "$work/results" "$work/fixtures"
work=$(realpath "$work")
jb=$(realpath "${J2K_WORK:-target/j2k}/oracle")
ab=$(realpath "${AVC_WORK:-target/avc}/oracle")
fixtures="$work/fixtures"

"${CXX:-c++}" -std=c++20 -O2 -Wall -Wextra -I"$jb" -I"$src/libheif/api" -I"$src/include" \
  -c benchmarks/sequence/uncompressed_capture.cc -o "$work/reader.o"
for group in j2k avc; do
  if [[ $group == j2k ]]; then
    b=$jb
    suites=(ffmpeg_decode_bitdepth encode_htj2k encode_jpeg2000 jpeg2000_openjpeg_grid_limit jpeg2000_signed_components jpeg2000)
  else
    b=$ab
    suites=(inband_coded_size_limit avc_box)
  fi
  cmake --build "$b" --parallel "${JOBS:-3}" --target "${suites[@]}"
  for name in "${suites[@]}"; do
    (cd "$b/tests" && LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" "./$name" -r junit -o "$work/results/$name.xml")
  done
done
cp "$jb/tests/"encode_{htj2k,j2k}_rgb_{lossy,lossless}.heif "$fixtures/"
cp "$jb/tests/libheif_test_output/"ffmpeg_j2k_{mono,yuv444_}{8,10,12,16}.heif "$fixtures/"
for t in jpeg2000_openjpeg_grid_limit jpeg2000_signed_components inband_coded_size_limit; do
  b=$jb
  if [[ $t == inband_coded_size_limit ]]; then b=$ab; fi
  dir="$fixtures/$t"
  mkdir -p "$dir"
  "${CXX:-c++}" -o "$work/capture" "$b/tests/CMakeFiles/$t.dir/$t.cc.o" \
    "$work/reader.o" "$b/tests/libtestframework.a" -L"$b/libheif" -lheif -pthread \
    -Wl,--wrap=heif_context_read_from_memory_without_copy
  (cd "$dir" && LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" "$work/capture" --order decl)
done
