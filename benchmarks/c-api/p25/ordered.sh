#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Sourced by the optional-plugin step after the second upstream build.
run="$work/p25-interop"
p25="$PWD/benchmarks/c-api/p25"
export P25_REPORT="$work/p25" P235_REPORT="$work/p23" P235_WORK="$run" P235_REF="$prefix/lib"
export P25_REF_ON="$(dirname "$extra")" P25_RUST_ON="$(dirname "$rust")" P25_RUST_OFF="$run/builtin"
export PYTHONPATH="$p25/../p235${PYTHONPATH:+:$PYTHONPATH}"
export LIBHEIF_PLUGIN_PATH="$run/empty"
mkdir -p "$LIBHEIF_PLUGIN_PATH" "$P25_REPORT"
common=(-std=c11 -Wall -Wextra -Werror -O2 -fPIC -pthread -Wno-unused-function -Wno-deprecated-declarations -I"$prefix/include")
cc "${common[@]}" -DMODULE -shared "$p25/ordered.c" -o "$run/ordered.so"
cc "${common[@]}" -Wl,--export-dynamic "$p25/ordered.c" -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" -lheif -ldl -o "$run/ordered"
python3 "$p25/ordered.py"
