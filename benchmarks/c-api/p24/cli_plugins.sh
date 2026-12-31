#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build one CLI and one copy of each upstream plugin. Swap only libheif.so.1.
set -euo pipefail
cd "$(dirname "$0")/../../.."
src="$PWD/benchmarks/c-api/p24"
up="$PWD/target/libheif-bench/libheif-1.23.7"
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
out=$(realpath -m "${P24_REPORT:-target/conditional/p24}")
mkdir -p "$out"
run=$(mktemp -d "$out/plugins.XXXXXXXX")
trap 'rm -rf -- "$run"' EXIT
export TMPDIR="$run" P24_REPORT="$out" LC_ALL=C
build="$run/original"
codecs=(JPEG_DECODER JPEG_ENCODER OpenJPEG_DECODER OpenJPEG_ENCODER OPENJPH_ENCODER
        X264 VVDEC VVENC FFMPEG_DECODER)
flags=()
for name in "${codecs[@]}"; do flags+=("-DWITH_${name}=ON" "-DWITH_${name}_PLUGIN=ON"); done
cmake -S "$up" -B "$build" -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_FLAGS_RELEASE="-O1 -DNDEBUG -ffp-contract=off" \
    -DENABLE_PLUGIN_LOADING=ON -DWITH_EXAMPLES=ON -DWITH_EXAMPLE_HEIF_VIEW=OFF -DWITH_EXAMPLE_HEIF_THUMB=OFF -DBUILD_TESTING=OFF -DWITH_GDK_PIXBUF=OFF \
    -DWITH_X265=OFF -DWITH_DAV1D=OFF -DWITH_AOM_DECODER=OFF -DWITH_AOM_ENCODER=OFF \
    -DCMAKE_DISABLE_FIND_PACKAGE_TIFF=ON -DCMAKE_DISABLE_FIND_PACKAGE_WEBP=ON \
    -DWITH_OpenH264_DECODER=OFF -DWITH_LIBDE265=OFF -DWITH_LIBSHARPYUV=OFF -DWITH_HEADER_COMPRESSION=OFF "${flags[@]}"
cmake --build "$build" --parallel "${JOBS:-3}" --target heif-enc heif-{jpegdec,jpegenc,j2kdec,j2kenc,jphenc,x264,vvdec,vvenc,ffmpegdec}
cargo build --locked -p heif-capi --features plugin-discovery
mkdir "$run/rust"
ln -s "$(realpath "${CARGO_TARGET_DIR:-target}/debug/libheif.so")" "$run/rust/libheif.so.1"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -Wno-deprecated-declarations \
    -I"$prefix/include" "$src/reopen.c" -L"$build/libheif" \
    -Wl,-rpath-link,"$build/libheif:${LD_LIBRARY_PATH:-}" -lheif -ldl -o "$run/reopen"
cc -std=c11 -O2 -Wall -Wextra -Werror benchmarks/sequence/p233/openjpeg.c \
    $(pkg-config --libs --cflags libopenjp2) -o "$run/openjpeg"
controls=()
if [[ -n ${VVC_PREVIEW:-} ]]; then
    alternate=$(realpath "$VVC_PREVIEW/deps/aliasing/3.3.0/lib")
    test -f "$alternate/libvvdec.so.3"
    controls=(--control "$alternate")
fi
python3 "$src/cli_plugins.py" --original "$build/libheif" --plugins "$build/libheif/plugins" \
    --encoder "$build/examples/heif-enc" --rust "$run/rust" --reopen "$run/reopen" \
    --openjpeg "$run/openjpeg" "${controls[@]}"
