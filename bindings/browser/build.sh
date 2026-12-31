#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use the real 1.23.7 Embind registrations and post.js over Rust's C archive.
set -euo pipefail
cd "$(dirname "$0")/../.."
here=$PWD/bindings/browser
work=$(realpath -m "${BROWSER_WORK:-target/embind}")
cache=$(realpath -m "${BROWSER_CACHE:-$work/archives}")
mkdir -p "$work" "$cache"
mode=${1:-fast}
case "$mode" in fast|full|--check) ;; *) echo "usage: $0 [fast|full|--check]" >&2; exit 2 ;; esac
fetch() {
    local path=$cache/$3
    if [[ ! -s "$path" ]]; then
        curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 \
            "https://github.com/$1/releases/download/v$2/$3" -o "$path"
    fi
    echo "$4  $path" | sha256sum -c -
    tar -xzf "$path" -C "$work"
}
fetch strukturag/libheif 1.23.7 libheif-1.23.7.tar.gz f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475
fetch lgdu/libde265-rs 0.1.2 libde265-rs-0.1.2-source.tar.gz a41c473ed8d1bc76129a64f41fc9068251f5974214fe7a77a97cf99e0cc0bd4c
source_dir="$work/libheif-1.23.7"
decoder="$work/libde265-rs-0.1.2"
headers="$source_dir/libheif/api/libheif"
sed -e 's/@PROJECT_VERSION_MAJOR@/1/g' -e 's/@PROJECT_VERSION_MINOR@/23/g' \
    -e 's/@PROJECT_VERSION_PATCH@/7/g' -e 's|@PLUGIN_DIRECTORY@||g' \
    "$headers/heif_version.h.in" > "$headers/heif_version.h"
# Keep the original fields and strides. Subsampled chroma has fewer rows
# than luma, so its borrowed JS view must stop at the end of its own plane.
python3 - "$headers/heif_emscripten.h" "$work/heif_embind.h" <<'PY'
from pathlib import Path
import sys
data = Path(sys.argv[1]).read_text()
old = "typed_memory_view(stride * height, plane)"
if data.count(old) != 1:
    raise ValueError("unexpected 1.23.7 channel view")
Path(sys.argv[2]).write_text(data.replace(old,
    "typed_memory_view(stride * heif_image_get_height(image, channel), plane)"))
PY
target=wasm32-unknown-emscripten
export CARGO_TARGET_DIR="${BROWSER_CARGO_TARGET:-$work/cargo}"
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=4
export HEIF_RS_DISABLED=dav1d,aom_encoder,x265,multithreading,parallel_tiles
unset HEIF_RS_SHARPYUV_DIR HEIF_RS_STATIC_SHARPYUV
lib="$CARGO_TARGET_DIR/$target/release"
compile=(--locked --lib --crate-type staticlib --target "$target" --release)
cargo rustc --manifest-path "$decoder/Cargo.toml" -p de265-ffi "${compile[@]}"
em++ -O2 -std=c++20 -DNDEBUG -I"$work" -I"$headers/.." -I"$headers" \
    -c "$here/bind.cc" -o "$work/embind.o"
# Raw helper exports which post.js also aliases. All typed functions and
# classes come from heif_emscripten.h, not from these untyped C functions.
raw=_malloc,_free,_memcpy,_heif_get_version_number_major,_heif_get_version_number_minor,_heif_get_version_number_maintenance
raw+=,_heif_image_get_width,_heif_image_get_height,_heif_image_get_plane_readonly2,_heif_image_has_channel
raw+=,_heif_image_get_colorspace,_heif_image_get_chroma_format,_heif_image_get_bits_per_pixel_range
raw+=,_heif_image_handle_get_item_id,_heif_context_get_primary_image_ID
link=(-lembind --post-js "$source_dir/post.js" -sDYNAMIC_EXECUTION=0 -sWASM_ASYNC_COMPILATION=0
      -sMODULARIZE -sEXPORT_NAME=libheif -sALLOW_MEMORY_GROWTH -sSTACK_SIZE=4194304
      -sINITIAL_MEMORY=33554432 "-sEXPORTED_FUNCTIONS=$raw" -O2)
candidate() {
    local output=$work/$1
    local flags=()
    if [[ $1 == fast ]]; then flags+=(--features heif-heic/emscripten-fast); fi
    cargo rustc -p heif-capi --no-default-features "${flags[@]}" "${compile[@]}"
    mkdir -p "$output"
    em++ "$work/embind.o" "$lib/libheif.a" "$lib/libde265.a" "${link[@]}" \
        --post-js "$here/ownership.js" -o "$output/libheif.js"
    cp LICENSE COPYING "$output/"
    cp "$decoder/NOTICE" "$output/libde265-rs.NOTICE"
    cp "$decoder/COPYING.LESSER" "$output/libde265-rs.COPYING.LESSER"
    cp "$source_dir/COPYING" "$output/libheif.COPYING"
    (cd "$output" && sha256sum libheif.js libheif.wasm > SHA256SUMS)
}
if [[ $mode == --check ]]; then
    candidate fast
    candidate full
    fetch strukturag/libde265 1.1.3 libde265-1.1.3.tar.gz 554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905
    (source "$here/reference.sh")
    for variant in reference fast full; do
        # libheif's own unmodified test requires ../libheif.js and the example.
        (
            cd "$work/$variant"
            mkdir -p scripts examples
            cp "$source_dir/scripts/test-javascript.js" scripts/
            ln -sfn "$source_dir/examples/example.heic" examples/example.heic
            node scripts/test-javascript.js
        )
    done
    python3 "$here/check.py" browser "$work" "$source_dir"
else
    candidate "$mode"
fi
