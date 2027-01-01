#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Sourced by the P23 client harness. Reuse the exact fixture packets,
# headers and library paths, once per build contract.
p25="$src/../p25"
export P25_REPORT="$work/p25"
export PYTHONPATH="$src:$src/../p24:$src/..${PYTHONPATH:+:$PYTHONPATH}"
mkdir -p "$P25_REPORT"
if [[ ${1:-} == compression ]]; then
    python3 "$p25/bounds.py"
else
    for tool in edit epochs; do
        cc -std=c11 -O2 -fPIC -Wall -Wextra -Werror -Wno-unused-function -Wno-deprecated-declarations \
            -I"$prefix/include" "$p25/$tool.c" -L"$prefix/lib" \
            -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" -lheif -ldl -o "$run/$tool"
    done
    python3 "$p25/epochs.py"
    if [[ -n ${P24_CORPUS_WRITER:-} ]]; then
        cp "$run/edit" "$P24_CORPUS_WRITER/edit"
        cp "$run"/420{,b}.{heic,avif}.{config,packet} "$work/p25-interop/"
    fi
fi
