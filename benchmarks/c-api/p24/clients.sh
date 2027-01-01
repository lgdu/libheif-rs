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
    cc -std=c11 -DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1 -O2 -Wall -Wextra -Werror -Wno-unused-function \
        -I"$P235_REF/../include" -I"$source_dir/libheif/api" -Icrates/heif-capi/include \
        "$p24_dir/slices.c" -L"$P235_X" -Wl,-rpath-link,"$LD_LIBRARY_PATH" -lheif -ldl -o "$run/slices"
    python3 "$p24_dir/slices.py"
else
    # First run all default-only probes. Switch to the opt-in writer last.
    rustc --edition=2024 "${args[@]}" "$p24_dir/joint.rs" -o "$run/joint-rs"
    python3 "$p24_dir/joint.py"
    python3 "$p24_dir/open_gop.py"
    rustc --edition=2024 "${args[@]}" "$p24_dir/planes.rs" -o "$run/planes-rs"
    python3 "$p24_dir/planes.py"
    rustc --edition=2024 "${args[@]}" "$p24_dir/lossless.rs" -o "$run/lossless"
    python3 "$p24_dir/lossless.py"
    reg="$run/regions"
    mkdir -p "$reg"
    rustc --edition=2024 "${args[@]}" benchmarks/sequence/main.rs -o "$reg/rust"
    c++ -std=c++17 -O2 -Wall -Wextra -I"$prefix/include" benchmarks/sequence/reference.cc \
        -L"$prefix/lib" -Wl,--disable-new-dtags,-rpath,"$prefix/lib" \
        -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" -lheif -o "$reg/reference"
    python3 benchmarks/sequence/regions.py --work "$reg" --check
    cp "$reg/regions.csv" "$P24_REPORT/p24-regions.csv"
    for probe in messages movie_alpha; do
        cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -Wno-deprecated-declarations \
            -I"$prefix/include" "$p24_dir/$probe.c" -L"$prefix/lib" \
            -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" -lheif -ldl -o "$run/$probe"
    done
    python3 "$p24_dir/movie_alpha.py"
    cargo build --locked --no-default-features --target-dir "$run/import-build" -p heif-capi
    mkdir -p "$run/builtin"
    ln -s "$run/import-build/debug/libheif.so" "$run/builtin/libheif.so.1"
    P24_BUILTIN="$run/builtin" python3 "$p24_dir/messages.py"
    if [[ -n ${P24_CORPUS_WRITER:-} ]]; then
        # The next feature build will replace this symlink's target.
        mkdir -p "$work/p25-interop/builtin"
        cp -L "$run/builtin/libheif.so.1" "$work/p25-interop/builtin/"
    fi
    (source "$p24_dir/editable.sh")
fi
