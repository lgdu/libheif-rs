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
"${CXX:-c++}" -std=c++17 -O3 -ffp-contract=off -DNDEBUG -pthread -Wall -Wextra -pedantic \
  -I"$ref/include" "$dir/reference.cc" -L"$ref/lib" -Wl,-rpath-link,"$de/lib" -lheif \
  -o "$dir/bin/reference"
LD_LIBRARY_PATH="$de/lib:$ref/lib" ldd "$dir/bin/reference" | grep -E 'libheif|libde265'
sha256sum "$dir/bin/reference"
