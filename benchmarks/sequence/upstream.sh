#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use a separate tree. The stsc and sdtp tests need non-public C++ symbols.
set -euo pipefail
cd "$(dirname "$0")/../.."
src="$PWD/target/libheif-bench/libheif-1.23.7"
work="${SEQUENCE_TESTS:-$PWD/target/sequence-upstream}"
cmake -S "$src" -B "$work" -DCMAKE_BUILD_TYPE=Release \
    -DBUILD_TESTING=ON -DWITH_REDUCED_VISIBILITY=OFF -DBUILD_DOCUMENTATION=OFF \
    -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=OFF \
    -DWITH_UNCOMPRESSED_CODEC=ON -DWITH_LIBDE265=ON -DWITH_X265=ON \
    -DWITH_DAV1D=ON -DWITH_AOM_ENCODER=ON -DWITH_AOM_DECODER=OFF \
    -DWITH_LIBSHARPYUV=OFF -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF \
    -DWITH_FFMPEG_DECODER=OFF
targets=(sdtp_sample_limit track_reference_duplicates file_layout image_description_metadata hevc_brands)
if [[ ${P10_EXTENDED:-0} == 1 ]]; then
    targets+=(region tai text text_internal omaf_boxes omaf)
fi
for file in "$src"/tests/{sequence_*,uncompressed_sequence_*}.cc; do
    name=$(basename "$file" .cc)
    targets+=("$name")
done
cmake --build "$work" --parallel "${JOBS:-3}" --target "${targets[@]}"
work=$(realpath "$work")
export LD_LIBRARY_PATH="$work/libheif${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
mkdir -p "$work/results"
for name in "${targets[@]}"; do
    (cd "$work/tests" && "./$name" --allow-running-no-tests -r junit -o "$work/results/$name.xml")
done
