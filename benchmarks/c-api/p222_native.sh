#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Compile each translation unit once per header version and swap the shared library.
set -euo pipefail
source_tree=${1:?libheif-1.23.7 source directory}
headers=${2:?installed headers}
provider=${3:?path to the Rust shared library}
report=${4:?output directory}
mkdir -p "$report"
work=$(mktemp -d "$report/p222.XXXXXXXX")
work=$(cd "$work" && pwd)
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$work"/{rust,upstream}
src=benchmarks/c-api
case "$(uname -s)" in
    Linux)
        name=libheif.so.1
        ref="${LIBHEIF_PREFIX:-$PWD/target/libheif-bench/install}/lib/$name"
        link=(-Wl,-rpath-link,"$(dirname "$ref")${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}")
        ;;
    Darwin|MSYS*|MINGW*)
        # Match the installed default MIME profile explicitly. Enabling
        # uncompressed image tiles would otherwise also opt in to zlib and
        # Brotli for MIME when the host happens to provide them. Linux tests
        # the extended profile in p235/layers.sh.
        codecs=OFF
        if [[ -n ${P24_DESKTOP_REFERENCE:-} ]]; then codecs=ON; fi
        cmake -S "$source_tree" -B "$work/build" -G Ninja \
            -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_FLAGS=-ffp-contract=off \
            -DBUILD_SHARED_LIBS=ON -DENABLE_PLUGIN_LOADING=ON -DBUILD_TESTING=OFF \
            -DBUILD_DOCUMENTATION=OFF -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF \
            -DWITH_LIBSHARPYUV=OFF -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF \
            -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF -DWITH_X265="$codecs" -DWITH_X265_PLUGIN=OFF \
            -DCMAKE_DISABLE_FIND_PACKAGE_ZLIB=ON -DCMAKE_DISABLE_FIND_PACKAGE_Brotli=ON \
            -DWITH_UNCOMPRESSED_CODEC="$codecs" -DWITH_AOM_ENCODER_PLUGIN=OFF \
            -DWITH_AOM_ENCODER="$codecs" -DWITH_AOM_DECODER=OFF -DWITH_JPEG_DECODER=OFF \
            -DWITH_RAV1E=OFF -DWITH_SvtEnc=OFF -DWITH_OpenH264_DECODER=OFF
        cmake --build "$work/build" --target heif --parallel 3
        mkdir "$work/empty"
        export LIBHEIF_PLUGIN_PATH="$work/empty"
        link=()
        if [[ $(uname -s) == Darwin ]]; then
            name=libheif.1.dylib
            ref="$work/build/libheif/$name"
            link=(-Wl,-rpath,"$(dirname "$ref")")
        else
            ref=$(find "$work/build" -iname '*heif*.dll' -print -quit)
            name=$(basename "$ref")
        fi
        ;;
    *) exit 2 ;;
esac
test -s "$ref"
if [[ -n ${P24_DESKTOP_REFERENCE:-} ]]; then
    cp -L "$ref" "$P24_DESKTOP_REFERENCE"
fi
cp -L "$ref" "$work/upstream/$name"
cp -L "$provider" "$work/rust/$name"
common=(-O2 -Wall -Wextra -Werror -isystem "$headers")
"${CC:-cc}" -std=c11 "${common[@]}" "$src/p217_prefix.c" "$ref" "${link[@]}" -o "$work/prefix"
"${CXX:-c++}" -std=c++17 -pthread "${common[@]}" "$src/p217_async.cc" "$ref" "${link[@]}" -o "$work/handles"
export P235_REF="$work/upstream" P235_WORK="$work" P235_REPORT="${P235_REPORT:-$report}"
mkdir -p "$P235_REPORT"
"${CXX:-c++}" -std=c++17 -pthread "${common[@]}" "$src/p235/owners.cc" "$ref" "${link[@]}" -o "$work/owners"
"${CC:-cc}" -std=c11 "${common[@]}" "$src/p235/private.c" "$ref" "${link[@]}" -o "$work/private"
python3 "$src/p235/owners.py" --prepare
source "$src/p235/history.sh"
inputs=("$source_tree"/tests/data/clap_cropped.{heic,avif})
for side in upstream rust; do
    (
        dir="$work/$side"
        case "$(uname -s)" in
            Linux) export LD_LIBRARY_PATH="$dir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" ;;
            Darwin) export DYLD_LIBRARY_PATH="$dir" ;;
            *) export PATH="$dir:$PATH" ;;
        esac
        "$work/prefix" libde265 "${inputs[0]}" >"$dir/heic.txt"
        "$work/prefix" dav1d "${inputs[1]}" >"$dir/avif.txt"
        "$work/handles" "${inputs[@]}" >"$dir/header.txt"
        "$work/handles" --late "${inputs[@]}" >"$dir/media.txt"
        "$work/owners" "$work"/progress.{heic,avif} >"$dir/owners.txt"
        for fmt in 1 4; do
            for first in 0 1; do
                "$work/private" "$fmt" "$first"
            done
        done >"$dir/private.txt"
        while read -r version opts; do
            for lang in c cxx; do "$work/app-$version-$lang" "${inputs[@]}"; done
        done <"$work/versions" >"$dir/history.txt"
    )
done
python3 "$src/p222_native.py" "$work" "$report"
python3 "$src/p235/owners.py"
python3 "$src/p235/private.py"
python3 "$src/p235/history.py" compare
if [[ $(uname -s) != Linux ]]; then
    bash "$src/p235/reload.sh" "$headers" "$ref" 1 "$P235_REPORT" upstream
fi
