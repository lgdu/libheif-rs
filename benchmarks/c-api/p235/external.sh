#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use the same release and the pinned libavif as the P20 three-reader cases.
set -euo pipefail
src=$(realpath "$(dirname "$0")")
export P235_REF="$(realpath "$1/lib")" P235_REPORT="$C_API_WORK/p23"
P235_WORK=$(mktemp -d "$C_API_WORK/strict.XXXXXXXX")
export P235_WORK
trap 'rm -rf -- "$P235_WORK"' EXIT
mkdir -p "$P235_WORK/rust" "$P235_REPORT"
ln -s "$(realpath "$2")" "$P235_WORK/rust/libheif.so.1"
c++ -std=c++17 -O2 -Wall -Wextra -Werror \
    -I"$P235_REF/../include" "$src/../p182_grid.cc" -L"$P235_REF" -Wl,-rpath-link,"$P235_REF:$LD_LIBRARY_PATH" -lheif -o "$P235_WORK/grid"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$1/include" \
    "$src/probe.c" -L"$P235_REF" -Wl,-rpath-link,"$P235_REF:$LD_LIBRARY_PATH" -lheif -ldl -o "$P235_WORK/probe"
cc -Wall -Wextra -Werror -I"$3/source/include" "$src/../p192_avif.c" "$3/build/libavif.a" \
    -ldav1d -pthread -lm -o "$P235_WORK/avif"
python3 "$src/branded.py"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$1/include" \
    "$src/signal.c" -L"$P235_REF" -Wl,-rpath-link,"$P235_REF:$LD_LIBRARY_PATH" -lheif -ldl -o "$P235_WORK/signal"
python3 "$src/profiles.py"
