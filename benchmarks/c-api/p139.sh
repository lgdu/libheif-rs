#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after package.sh, using installed DSOs, archive and original C headers.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath "${C_API_WORK:-target/c-api}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
ref=$(dirname "$(realpath "${LIBHEIF_EXTRA:-$work/extra/libheif/libheif.so.1}")")
pkg=$work/packages
dir=$work/p139
mkdir -p "$dir"
export PKG_CONFIG_PATH="$pkg/fuzzing/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
read -ra libs <<<"$(pkg-config --static --libs libheif)"
for lang in c cxx; do
    cc=("${CC:-cc}" -std=c11)
    if [[ $lang == cxx ]]; then cc=("${CXX:-c++}" -std=c++17 -x c++); fi
    "${cc[@]}" -I"$prefix/include" -fPIC -Wall -Wextra -Werror -O2 -c benchmarks/c-api/p139.c -o "$dir/$lang.o"
    "${CXX:-c++}" "$dir/$lang.o" -L"$prefix/lib" -lheif -o "$dir/$lang"
    "${CXX:-c++}" "$dir/$lang.o" "${libs[@]}" -o "$dir/$lang-static"
    if ldd "$dir/$lang-static" | grep -F 'libheif.so'; then exit 1; fi
done
invoke() {
    local who=$1 lang=$2
    shift 2
    if [[ $who == static ]]; then
        "$dir/$lang-static" "$@"
    else
        local path="$pkg/$who/lib"
        if [[ $who == upstream ]]; then path=$ref; fi
        local env="$path:${LD_LIBRARY_PATH:-}"
        LD_LIBRARY_PATH="$env" ldd "$dir/$lang" | grep -F "libheif.so.1 => $path/" >/dev/null
        LD_LIBRARY_PATH="$env" LD_BIND_NOW=1 "$dir/$lang" "$@"
    fi
}
providers=(upstream release release-noplugins static)
table=$work/p13-mask.csv
echo 'writer,language,reader,client,width,height,bytes' > "$table"
for writer in "${providers[@]}"; do
    for lang in c cxx; do
        file=$dir/$writer-$lang.heif
        invoke "$writer" "$lang" write "$file"
        for reader in "${providers[@]}"; do
            for client in c cxx; do
                invoke "$reader" "$client" read "$file"
                echo "$writer,$lang,$reader,$client,67,23,1541" >> "$table"
            done
        done
    done
done
