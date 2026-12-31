#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Link the upstream plugin translation units, with independent IDs on the
# two versioned tables. Native codec functions and payloads are unchanged.
set -euo pipefail
src=$(dirname "$0")
tree=${LIBHEIF_SOURCE:-target/libheif-bench/libheif-1.23.7}/libheif
cxx=("${CXX:-c++}" -std=c++20 -O2 -ffunction-sections -fdata-sections -I"$P235_REF/../include" -I"$tree" -I"$tree/.." -I"${LIBHEIF_BUILD:-target/libheif-bench/build}")
"${cxx[@]}" "$src/pools.cc" "$tree"/plugins/decoder_{dav1d,libde265}.cc "$tree/common_utils.cc" \
 "$tree/api/libheif/heif_plugin.cc" -Wl,--gc-sections,--wrap=de265_start_worker_threads,--wrap=dav1d_open \
 -L"$P235_REF" -Wl,-rpath-link,"$P235_REF:$LD_LIBRARY_PATH" -lheif -pthread \
 $(pkg-config --cflags --libs libde265 dav1d) -o "$P235_WORK/pools"
