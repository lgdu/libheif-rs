#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use the same conditional dependencies and library selections as P23.
set -euo pipefail
cd "$(dirname "$0")/../../.."
: "${AVC_WORK:?AVC oracle}" "${J2K_WORK:?JPEG 2000 oracle}"
export AVC_WORK="$(realpath "$AVC_WORK")" J2K_WORK="$(realpath "$J2K_WORK")"
src="$PWD/benchmarks/c-api/p24"
ref="$PWD/target/libheif-bench/libheif-1.23.7"
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
out=$(realpath -m "${P24_REPORT:-target/conditional/p24}")
mkdir -p "$out"
run=$(mktemp -d "$out/optional.XXXXXXXX")
trap 'rm -rf -- "$run"' EXIT
export P24_REPORT="$out" P235_REPORT="$out" P235_REF="$prefix/lib" P235_WORK="$run"
export PYTHONPATH="$src/../p235:${PYTHONPATH:-}"
lib=$(realpath -m "${CARGO_TARGET_DIR:-target}/debug")
cargo build --locked -p heif-capi -p heif-core -p heif-pixels -p heif-heic -p heif-avif \
    -p heif-avc -p heif-j2k --features heif-heic/kvazaar,heif-avif/rav1e,heif-avif/svt,heif-avc/ffmpeg,heif-avc/x264,heif-j2k/ffmpeg,heif-j2k/openjph
mkdir "$run/rust"
ln -s "$lib/libheif.so" "$run/rust/libheif.so.1"
args=(-L "dependency=$lib" -L "dependency=$lib/deps")
for dir in "$lib"/build/*/*/out; do
    if [[ -d "$dir" ]]; then args+=(-L "dependency=$dir"); fi
done
for i in core pixels avc j2k heic avif; do args+=(--extern "heif_$i=$lib/libheif_$i.rlib"); done
rustc --edition=2024 --cfg p24_codecs "${args[@]}" "$src/lossless.rs" -o "$run/lossless"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
    "$src/../p235/probe.c" -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" \
    -lheif -ldl -o "$run/probe"
python3 "$src/lossless.py" --optional
s233="$PWD/benchmarks/sequence/p233"
c++ -std=c++17 -O2 -I"$AVC_WORK/oracle" -I"$ref/libheif/api" -I"$ref/include" \
    "$s233/../p216/read.cc" -L"$AVC_WORK/oracle/libheif" \
    -Wl,-rpath-link,"$AVC_WORK/oracle/libheif:$LD_LIBRARY_PATH" -lheif -o "$run/read"
cc -Wall -Wextra -Werror -std=c11 "$s233/openjpeg.c" $(pkg-config --libs --cflags libopenjp2) -o "$run/openjpeg"
c++ -std=c++17 -Wall -Wextra -Werror -O2 "$s233/levels.cc" $(pkg-config --cflags --libs openjph) -o "$run/levels"
python3 "$src/reversible.py"
