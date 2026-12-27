#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after benchmarks/c-api/native.sh clients and optional.
set -euo pipefail
cd "$(dirname "$0")/../.."
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath -m "${C_API_WORK:-target/c-api}")
extra=${LIBHEIF_EXTRA:-$work/extra/libheif/libheif.so.1}
dir="$work/p134-tracks"
mkdir -p "$dir"
args=(-Wall -Wextra -Werror -O2 -I"$prefix/include" benchmarks/c-api/p134_tracks.c -L"$prefix/lib" -lheif -ldl)
"${CC:-cc}" -std=c11 "${args[@]}" -o "$dir/c"
"${CXX:-c++}" -std=c++17 -x c++ "${args[@]}" -o "$dir/cxx"
python3 benchmarks/c-api/p134_tracks.py "$dir" "$extra" "$work/rust/libheif.so.1"
