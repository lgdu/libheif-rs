#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Sourced after the P23 clients. Reuse identical compressed fixtures,
# upstream headers and library paths. Keep the two feature builds distinct.
p24_dir="$src/../p24"
export PYTHONPATH="$src:$p24_dir${PYTHONPATH:+:$PYTHONPATH}"
export P24_REPORT="$work/p24"
mkdir -p "$P24_REPORT"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -Wno-deprecated-declarations \
    -I"$P235_REF/../include" "$p24_dir/write.c" -L"$P235_REF" \
    -Wl,-rpath-link,"$P235_REF:$LD_LIBRARY_PATH" -lheif -ldl -o "$run/write"
rustc --edition=2024 "${args[@]}" "$p24_dir/write.rs" -o "$run/write-rs"
if [[ ${1:-} == compression ]]; then
    rustc --edition=2024 "${args[@]}" "$src/links.rs" -o "$run/links"
    (cd "$run" && ./links >/dev/null)
    P24_HEADER=1 python3 "$p24_dir/rewrite.py"
else
    python3 "$p24_dir/rewrite.py"
    rustc --edition=2024 "${args[@]}" "$p24_dir/joint.rs" -o "$run/joint-rs"
    python3 "$p24_dir/joint.py"
    rustc --edition=2024 "${args[@]}" "$p24_dir/planes.rs" -o "$run/planes-rs"
    python3 "$p24_dir/planes.py"
fi
