#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
source benchmarks/c-api/p22_env.sh
rustc --edition=2024 "${args[@]}" benchmarks/c-api/p234_inputs.rs -o "$run/inputs"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
   benchmarks/c-api/p234_decoder.c -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" \
   -lheif -ldl -pthread -o "$run/decoder"
python3 benchmarks/c-api/p234_cases.py "$run" "$prefix/lib" "$work/p23"
