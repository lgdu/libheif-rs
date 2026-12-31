#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Sourced in a subshell by clients.sh, *after* the stock contract was checked.
# Build the opt-in writer privately. Do not replace the default target library.
if [[ -z ${P24_WRITER_LIB:-} ]]; then
    cargo build --locked --target-dir "$run/import-build" -p heif-capi --features imported-writeback
    P24_WRITER_LIB="$run/import-build/debug/libheif.so"
fi
ln -sfn "$(realpath "$P24_WRITER_LIB")" "$run/rust/libheif.so.1"
export P24_WRITEBACK=1 P235_REPORT="$P24_REPORT"
for probe in display profiles; do
    cc -std=c11 -Wall -Wextra -Werror -O2 -I"$prefix/include" "$src/../$probe.c" \
        -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" -lheif -ldl -o "$run/$probe"
done
python3 "$src/../processing.py" --work "$run" --original "$prefix/lib/libheif.so.1" \
    --rust "$run/rust/libheif.so.1" --verify-writeback
python3 "$p24_dir/rewrite.py"
python3 "$src/directory.py"
python3 "$src/edits.py"
rustc --edition=2024 "${args[@]}" benchmarks/c-api/p222_cases.rs -o "$run/cases"
for test in graph decoder; do
    cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
        "benchmarks/c-api/p222_$test.c" -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" \
        -lheif -ldl -o "$run/$test"
done
python3 benchmarks/c-api/p222_cases.py "$run" "$prefix/lib" "$P24_REPORT"
c++ -std=c++17 -Wall -Wextra -Werror -O2 -fPIC -I"$prefix/include" \
    benchmarks/c-api/p211_collection.cc -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" \
    -lheif -ldl -o "$run/collection"
collection() {
    local root=$1
    shift
    LD_LIBRARY_PATH="$root:$LD_LIBRARY_PATH" "$run/collection" "$root/libheif.so.1" "$@"
}
echo "source,primary,index,width,height,rgba" > "$P24_REPORT/p24-collection.csv"
for who in upstream extended; do
    from="$prefix/lib"
    if [[ $who == extended ]]; then from="$run/rust"; fi
    for primary in 0 1; do
        pair="$run/album-$who-$primary.heif"
        collection "$from" write "$pair" "$primary"
        collection "$prefix/lib" read "$pair" "$primary" > "$run/original-pair"
        collection "$run/rust" read-writeback "$pair" "$primary" > "$run/extended-pair"
        cmp "$run/original-pair" "$run/extended-pair"
        sed "s/^/$who,/" "$run/extended-pair" >> "$P24_REPORT/p24-collection.csv"
    done
done

# The shared build and the clients disappear with the interop scratch directory.
# Keep only these two binaries for the later public-corpus step, never in reports.
if [[ -n ${P24_CORPUS_WRITER:-} ]]; then
    mkdir -p "$P24_CORPUS_WRITER"
    cp -L "$P24_WRITER_LIB" "$P24_CORPUS_WRITER/libheif.so.1"
    cp "$run/write" "$P24_CORPUS_WRITER/write"
fi
