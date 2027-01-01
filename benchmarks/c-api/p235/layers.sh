#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use isolated builds so the default 466-symbol library remains unchanged.
set -euo pipefail
cd "$(dirname "$0")/../../.."
src="$PWD/benchmarks/c-api/p235"
work=$(realpath -m "${C_API_WORK:-target/c-api}")
mkdir -p "$work/p23"
run=$(mktemp -d "$work/layers.XXXXXXXX")
trap 'rm -rf -- "$run"' EXIT
export P235_WORK="$run" P235_REPORT="$work/p23"
export P235_REF="${LIBHEIF_PREFIX:-$PWD/target/libheif-bench/install}/lib"
de=${DE265_PREFIX:-$work/de265}
export PKG_CONFIG_PATH="$de/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
export LD_LIBRARY_PATH="$de/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LIBRARY_PATH="$de/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
source_dir="$PWD/target/libheif-bench/libheif-1.23.7"
if [[ -z ${P235_X:-} ]]; then
    cmake -S "$source_dir" -B "$run/extra" -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_FLAGS=-ffp-contract=off \
        -DBUILD_SHARED_LIBS=ON -DENABLE_EXPERIMENTAL_FEATURES=ON -DENABLE_PLUGIN_LOADING=OFF \
        -DWITH_HEADER_COMPRESSION=ON -DWITH_EXAMPLES=OFF -DBUILD_TESTING=OFF -DWITH_GDK_PIXBUF=OFF -DWITH_LIBSHARPYUV=OFF \
        -DWITH_LIBDE265=ON -DWITH_X265=ON -DWITH_AOM_ENCODER=ON -DWITH_AOM_DECODER=OFF -DWITH_DAV1D=ON
    cmake --build "$run/extra" --target heif --parallel "${JOBS:-4}"
    export P235_X="$run/extra/libheif"
fi
cargo build --locked -p heif-core -p heif-pixels -p heif-avif -p heif-heic -p heif-capi --features heif-capi/experimental-images,heif-capi/header-compression,heif-capi/imported-writeback --target-dir "$run/exp-build"
lib="$run/exp-build/debug"
args=(-L "dependency=$lib" -L "dependency=$lib/deps")
for path in "$lib"/build/*/*/out; do
    if [[ -d "$path" ]]; then args+=(-L "dependency=$path"); fi
done
for i in core pixels avif heic; do args+=(--extern "heif_$i=$lib/libheif_$i.rlib"); done
rustc --edition=2024 "${args[@]}" "$src/make.rs" -o "$run/make"
rustc --edition=2024 "${args[@]}" "$src/exif.rs" -o "$run/exif"
(cd "$run" && ./make)
mkdir "$run/exp"
ln -s "$run/exp-build/debug/libheif.so" "$run/exp/libheif.so.1"
bash "$src/clients.sh"
cc -std=c11 -DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1 -O2 -Wall -Wextra -Werror -Wno-unused-function \
    -I"$P235_REF/../include" -I"$source_dir/libheif/api" "$src/layers.c" \
    -L"$P235_X" -Wl,-rpath-link,"$LD_LIBRARY_PATH" -lheif -ldl -o "$run/layers"
python3 "$src/layers.py"
python3 "$src/volume.py"
python3 "$src/attachments.py"
source "$src/../p24/clients.sh" compression
source "$src/../p25/clients.sh" compression
# Repeat on a single binary per client with the matching extended MIME
# profile (libheif enables it through WITH_UNCOMPRESSED_CODEC).
python3 "$src/../p24/desktop/run.py" "$P235_REF/../include" "$run/exp/libheif.so.1" \
    "${LIBHEIF_EXTRA:-$work/extra/libheif/libheif.so.1}" "$source_dir" "$P24_REPORT" "linux-$(uname -m)"
