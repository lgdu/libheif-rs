#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../../.."
src=$PWD/benchmarks/c-api/p235
source benchmarks/c-api/p22_env.sh
export P235_WORK="$run" P235_REF="$prefix/lib" P235_REPORT="$work/p23"
mkdir -p "$P235_REPORT"
bash "$src/clients.sh"
rustc --edition=2024 "${args[@]}" "$src/make.rs" -o "$run/make"
(cd "$run" && ./make)
python3 "$src/directory.py"
python3 "$src/edits.py"
python3 "$src/compact.py"
python3 "$src/masks.py"
python3 "$src/diagnostics.py"
cc -std=c11 -Wall -Wextra -Werror -O2 "$src/temporal.c" \
    $(pkg-config --cflags --libs aom dav1d) -o "$run/temporal"
rustc --edition=2024 "${args[@]}" "$src/temporal.rs" -o "$run/temporal-rs"
python3 "$src/temporal.py"
