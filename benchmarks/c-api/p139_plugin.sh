#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after plugins.sh with the same LIBHEIF_EXTRA and C_API_WORK.
set -euo pipefail
cd "$(dirname "$0")/../.."
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath "${C_API_WORK:-target/c-api}")
extra=$(realpath "${LIBHEIF_EXTRA:-$work/extra/libheif/libheif.so.1}")
rust=$(realpath "${LIBHEIF_RUST:-$work/rust/libheif.so.1}")
dir="$work/p139-plugin"
mkdir -p "$dir"
args=(-std=c11 -fPIC -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include"
      benchmarks/c-api/p139_plugin.c -L"$prefix/lib" -lheif)
read -r -a aom <<<"$(pkg-config --cflags --libs aom)"
"${CC:-cc}" "${args[@]}" -ldl -lcrypto -o "$dir/client"
printf 'api,writer,reader,factory,error,visible_yuv\n' > "$dir/results.csv"
for v in 5 6; do
    "${CC:-cc}" "${args[@]}" -DPLUGIN_API=$v -shared "${aom[@]}" -o "$dir/$v.so"
    "${CC:-cc}" "${args[@]}" -DPLUGIN_API=$v -DDUMMY -shared "${aom[@]}" -o "$dir/$v-dummy.so"
    for reader in extra rust; do
        lib=${!reader}
        LD_LIBRARY_PATH="${lib%/*}:${LD_LIBRARY_PATH:-}" LD_BIND_NOW=1 \
            "$dir/client" "$lib" "$dir/$v-dummy.so" "$work/aom-plugins/extra.avif" dummy > "$dir/dummy"
        printf 'v%s,extra,%s,%s,none\n' "$v" "$reader" "$(cat "$dir/dummy")" >> "$dir/results.csv"
        for writer in extra rust; do
            out="$dir/v$v.$writer.$reader"
            LD_LIBRARY_PATH="${lib%/*}:${LD_LIBRARY_PATH:-}" LD_BIND_NOW=1 \
                "$dir/client" "$lib" "$dir/$v.so" "$work/aom-plugins/$writer.avif" > "$out"
            cmp "$work/aom-plugins/extra.extra" "$out"
            printf 'v%s,%s,%s,full,0/0,match\n' "$v" "$writer" "$reader" >> "$dir/results.csv"
        done
    done
done
mv "$dir/results.csv" "$work/p13-plugin.csv"
cat "$work/p13-plugin.csv"
