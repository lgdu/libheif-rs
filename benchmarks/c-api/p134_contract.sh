#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath -m "${C_API_WORK:-target/c-api}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
"${CXX:-c++}" -std=c++17 -O2 -Wall -Wextra -Werror -fPIC -I"$prefix/include" \
  benchmarks/c-api/p134_contract.cc -L"$prefix/lib" -lheif -ldl -o "$work/p134-contract"
for provider in original rust; do
    lib="$prefix/lib"
    if [[ "$provider" == rust ]]; then lib="$work/rust"; fi
    LD_LIBRARY_PATH="$lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" LD_BIND_NOW=1 \
        "$work/p134-contract" "$lib/libheif.so.1" target/libheif-bench/libheif-1.23.7/examples/example.heic \
        > "$work/p134-contract.$provider"
done
diff -u "$work/p134-contract.original" "$work/p134-contract.rust"
cp "$work/p134-contract.original" "$work/p134-contract.csv"
