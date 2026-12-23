#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
dir=$(cd "$(dirname "$0")" && pwd)
upstream=${UPSTREAM:-"$dir/../de265-compare/upstream"}
bench="$upstream/checkout/target/libheif-bench"
ref="$bench/install"
de="$upstream/de265-install"
grep -Fq 'static constexpr int default_max_decoding_threads = 4;' "$bench/libheif-1.23.7/libheif/context.h"
mkdir -p "$dir/bin"
jpeg=()
if [[ ${OPPO:-0} == 1 ]]; then
    test "$(pkg-config --modversion libturbojpeg)" = 2.1.5
    read -r -a jpeg <<<"-DWITH_OPPO $(pkg-config --cflags --libs libturbojpeg)"
fi
"${CXX:-c++}" -std=c++17 -O3 -ffp-contract=off -DNDEBUG -pthread -Wall -Wextra -pedantic \
  -I"$ref/include" "$dir/reference.cc" -L"$ref/lib" -Wl,-rpath-link,"$de/lib" -lheif "${jpeg[@]}" \
  -o "$dir/bin/reference"
LD_LIBRARY_PATH="$de/lib:$ref/lib:${LD_LIBRARY_PATH:-}" ldd "$dir/bin/reference" | grep -E 'libheif|libde265|libturbojpeg'
sha256sum "$dir/bin/reference"
