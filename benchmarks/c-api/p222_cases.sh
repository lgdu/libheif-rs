#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
source benchmarks/c-api/p22_env.sh
rustc --edition=2024 "${args[@]}" benchmarks/c-api/p222_cases.rs -o "$run/cases"
for test in graph decoder; do
    cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
        "benchmarks/c-api/p222_$test.c" -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" \
        -lheif -ldl -o "$run/$test"
done
python3 benchmarks/c-api/p222_cases.py "$run" "$prefix/lib" "$work/p22"
