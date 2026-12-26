#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux. Use the original v1.23.7 installation, not headers generated from Rust.
# Requires OpenSSL libcrypto development files for incremental checksums.
set -euo pipefail
cd "$(dirname "$0")/../.."
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath -m "${C_API_WORK:-target/c-api}")
script=compare.py
flags=()
case ${1:-} in
    --planes) script=planes.py; shift ;;
    --filters) script=filters.py; flags=(-DTEST_FILTERS); work="$work/filters"; shift ;;
esac
mkdir -p "$work"
"${CC:-cc}" -std=c11 -O2 -fPIC -Wall -Wextra -Werror -Wno-deprecated-declarations \
    "${flags[@]}" -I"$prefix/include" benchmarks/c-api/client.c -L"$prefix/lib" -lheif -ldl -lcrypto \
    -o "$work/client"
readelf -d "$work/client" | grep -F 'Shared library: [libheif.so.1]'
python3 "benchmarks/c-api/$script" --work "$work" --original "$prefix/lib/libheif.so.1" "$@"
