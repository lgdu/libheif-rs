#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after check.sh. Set LIBHEIF_EXTRA to the optional reference libheif.so.1
# with ENABLE_PLUGIN_LOADING and WITH_UNCOMPRESSED_CODEC enabled.
set -euo pipefail
cd "$(dirname "$0")/../.."
src=$(realpath "${LIBHEIF_SOURCE:-target/libheif-bench/libheif-1.23.7}")/libheif
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath -m "${C_API_WORK:-target/c-api}")
dir="$work/aom-plugins"
mkdir -p "$dir"
read -r -a aom <<<"$(pkg-config --cflags --libs aom)"
for kind in decoder encoder; do
    sources=("$src/plugins/${kind}_aom.cc" "$src/api/libheif/heif_plugin.cc")
    if [[ $kind == encoder ]]; then sources+=("$src/common_utils.cc" "$src/error.cc"); fi
    "${CXX:-c++}" -std=c++20 -shared -fPIC -O2 -DNDEBUG -I"$src" -I"$prefix/include" \
        -DPLUGIN_AOM_${kind^^}=1 "${sources[@]}" -L"$prefix/lib" -lheif "${aom[@]}" -o "$dir/$kind.so"
done
"${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Werror -Wno-deprecated-declarations -fPIC \
    -I"$prefix/include" benchmarks/c-api/upstream_plugins.c -L"$prefix/lib" -lheif -ldl -lcrypto \
    -o "$dir/client"

providers=(rust)
rust="$work/rust/libheif.so.1"
if [[ -n ${LIBHEIF_EXTRA:-} ]]; then
    extra=$(realpath "$LIBHEIF_EXTRA")
    providers+=(extra)
fi
invoke() {
    local name=$1
    shift
    local library=${!name}
    LD_LIBRARY_PATH="${library%/*}:${LD_LIBRARY_PATH:-}" LD_BIND_NOW=1 "$dir/client" "$library" "$@"
}
echo 'writer,reader,bytes,yuv_sha256' > "$work/c-plugins.csv"
for writer in "${providers[@]}"; do
    image="$dir/$writer.avif"
    invoke "$writer" write "$dir/encoder.so" "$image"
    for reader in "${providers[@]}"; do
        invoke "$reader" read "$dir/decoder.so" "$image" > "$dir/$writer.$reader"
        cmp "$dir/rust.rust" "$dir/$writer.$reader"
        echo "$writer,$reader,$(wc -c < "$image"),$(cat "$dir/$writer.$reader")" >> "$work/c-plugins.csv"
    done
done
cat "$work/c-plugins.csv"
