#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Reuse the pinned plugin sources and the VVC-enabled original. Link the
# same public C++ client once and explicitly register modules for Rust.
set -euo pipefail
cd "$(dirname "$0")/../../.."
: "${P24_VVC_ROOT:?directory containing the vvc-enabled original libheif.so.1}"
: "${LIBHEIF_RUST:?Rust libheif.so}"
src="$PWD/target/libheif-bench/libheif-1.23.7/libheif"
reference=$(realpath "$P24_VVC_ROOT")
export P24_VVC_ROOT="$reference"
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath -m "${P24_VVC_WORK:-target/conditional/vvc-plugins}")
export P24_VVC_WORK="$work" P24_REPORT="$(realpath -m "${P24_REPORT:-$work/results}")"
mkdir -p "$work"/{rust,empty} "$P24_REPORT"
ln -sfn "$(realpath "$LIBHEIF_RUST")" "$work/rust/libheif.so.1"
export LIBHEIF_PLUGIN_PATH="$work/empty"
compile=(-std=c++20 -DNDEBUG -O2 -I"$src" -I"$prefix/include")
module() {
    local name=$1 code=$2
    shift 2
    read -ra deps <<<"$(pkg-config --cflags --libs "$@")"
    "${CXX:-c++}" "${compile[@]}" -fPIC -shared -D"PLUGIN_$code"=1 \
        "$src/plugins/$name.cc" "$src/api/libheif/heif_plugin.cc" \
        -L"$reference" -lheif "${deps[@]}" -o "$work/$name.so"
}
module decoder_vvdec VVDEC libvvdec
module decoder_ffmpeg FFMPEG_DECODER libavcodec libavutil
module encoder_vvenc VVENC libvvenc
module encoder_uvg266 UVG266 uvg266
"${CXX:-c++}" "${compile[@]}" -Werror -Wall -Wextra -DP24_PLUGINS \
    benchmarks/sequence/vvc_reference.cc -L"$reference" -lheif -ldl \
    -Wl,-rpath-link,"$LD_LIBRARY_PATH" -o "$work/client"
target=$(realpath -m "${CARGO_TARGET_DIR:-target}")
cargo build --locked --manifest-path benchmarks/sequence/Cargo.toml \
    --target-dir "$target" --features vvc --bin vvc-worker
ln -sfn "$target/debug/vvc-worker" "$work/worker"
python3 benchmarks/c-api/p24/vvc_plugins.py
