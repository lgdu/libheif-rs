#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after check.sh and plugins.sh with the optional reference build.
set -euo pipefail
cd "$(dirname "$0")/../.."
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath "${C_API_WORK:-target/c-api}")
extra=$(realpath "${LIBHEIF_EXTRA:?expected plugin-enabled libheif.so.1}")
build=$(realpath "${CARGO_TARGET_DIR:-target}")
base="$work/discovery"
mkdir -p "$base"
"${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Werror -fPIC -I"$prefix/include" \
    benchmarks/c-api/discovery.c -L"$prefix/lib" -lheif -ldl -pthread -o "$base/client"
# Only scan fresh fixture directories, never unrelated build products.
tmp=$(mktemp -d "$base/inputs.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp"/{first,second,bad}
ln -s "$work/aom-plugins/encoder.so" "$tmp/first/encoder.so"
ln -s "$work/aom-plugins/decoder.so" "$tmp/second/decoder.so"
LIBHEIF_PLUGIN_DIRECTORY="$tmp/second" cargo build -p heif-capi --release --locked --features plugin-discovery
install -m755 "$build/release/libheif.so" "$base/libheif.so.1"
printf 'invalid library\n' > "$tmp/bad/invalid.so"
printf 'ignored file\n' > "$tmp/first/other.so.1"
run() {
    LD_LIBRARY_PATH="${1%/*}:${LD_LIBRARY_PATH:-}" LD_BIND_NOW=1 \
        timeout 20 "$base/client" "$1" "$2" "$tmp/first" "$tmp/second" "$tmp/bad"
}
run "$work/rust/libheif.so.1" disabled
run "$base/libheif.so.1" rollback
run "$base/libheif.so.1" configured
for lib in "$extra" "$base/libheif.so.1"; do
    {
        echo case,code,subcode
        for mode in paths nested context lazy retry threads; do
            run "$lib" "$mode"
        done
    } > "$base/results.csv"
    if [[ $lib == "$extra" ]]; then cp "$base/results.csv" "$base/upstream.csv"; fi
done
diff -u "$base/upstream.csv" "$base/results.csv"
cp "$base/results.csv" "$work/c-discovery.csv"
diff -u docs/c-discovery.csv "$work/c-discovery.csv"
cat "$work/c-discovery.csv"
