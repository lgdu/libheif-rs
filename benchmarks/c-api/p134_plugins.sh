#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after native.sh optional, using the same two unmodified AOM modules.
set -euo pipefail
cd "$(dirname "$0")/../.."
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath "${C_API_WORK:-target/c-api}")
rust=$work/rust/libheif.so.1
extra=$(realpath "${LIBHEIF_EXTRA:-$work/extra/libheif/libheif.so.1}")
dir=$work/p134-plugins
mkdir -p "$dir"/{rust,extra}
args=(-O2 -Wall -Wextra -Werror -Wno-deprecated-declarations -fPIC -I"$prefix/include"
      benchmarks/c-api/p134_plugins.c -L"$prefix/lib" -lheif -ldl -lcrypto)
"${CC:-cc}" -std=c11 "${args[@]}" -o "$dir/c"
"${CXX:-c++}" -x c++ -std=c++17 "${args[@]}" -o "$dir/cpp"
invoke() {
    local client=$1 provider=$2
    local library=${!provider}
    shift 2
    LD_LIBRARY_PATH="${library%/*}:${LD_LIBRARY_PATH:-}" LD_BIND_NOW=1 "$dir/$client" "$library" "$@"
}
echo 'writer,reader,client,input,mode,colorspace,chroma,layout_pixels_sha256' > "$work/p134-plugins.csv"
for writer in extra rust; do
    invoke c "$writer" write "$work/aom-plugins/encoder.so" "$dir/$writer"
    for reader in extra rust; do
        for client in c cpp; do
            dest="$dir/$writer-$reader-$client.csv"
            invoke "$client" "$reader" read "$work/aom-plugins/decoder.so" "$dir/$writer" > "$dest"
            diff -u "$dir/extra-extra-c.csv" "$dest"
            sed "s/^/$writer,$reader,$client,/" "$dest" >> "$work/p134-plugins.csv"
        done
    done
done
wc -l "$work/p134-plugins.csv"
