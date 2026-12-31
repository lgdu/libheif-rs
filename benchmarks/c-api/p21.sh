#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after native.sh reference and clients. Leave both baseline libraries intact.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath "${C_API_WORK:-target/c-api}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
src=$(realpath "${LIBHEIF_SOURCE:-target/libheif-bench/libheif-1.23.7}")
rust="$work/rust/libheif.so.1"
de=${DE265_PREFIX:-$work/de265}
export PKG_CONFIG_PATH="$de/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
export CMAKE_PREFIX_PATH="$de:${CMAKE_PREFIX_PATH:-}"
export LD_LIBRARY_PATH="$de/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LIBRARY_PATH="$de/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
pkg-config --exact-version=1.1.3 libde265
export LIBHEIF_TESTS="$src/tests"
reports="$work/p21"
samples=$(mktemp -d "$work/edit.XXXXXXXX")
trap 'rm -rf -- "$samples"' EXIT
mkdir -p "$reports"
python3 benchmarks/c-api/p211_clients.py --prefix "$prefix" --work "$work"
python3 bindings/browser/check.py native "$work" "$src" --prefix "$prefix"
bash benchmarks/c-api/p212_runtime.sh "$prefix" "$rust" "$samples" "$src"
cp "$samples/p212-runtime.csv" "$reports/runtime.csv"

# tili requires the experimental upstream profile. Never substitute it for
# the default 466-symbol oracle used for ordinary Grid, contexts and ICC.
exp=${P21_EXPERIMENTAL:-$work/experimental}
if [[ -z ${P21_EXPERIMENTAL:-} ]]; then
    cmake -S "$src" -B "$work/experimental-build" -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_INSTALL_PREFIX="$exp" -DCMAKE_INSTALL_LIBDIR=lib \
        -DCMAKE_CXX_FLAGS=-ffp-contract=off -DENABLE_EXPERIMENTAL_FEATURES=ON \
        -DBUILD_SHARED_LIBS=ON -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF \
        -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=OFF \
        -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF -DWITH_X265=OFF \
        -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF -DWITH_AOM_ENCODER=OFF \
        -DWITH_AOM_DECODER=OFF -DWITH_LIBSHARPYUV=OFF \
        -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF
    cmake --build "$work/experimental-build" --parallel "${JOBS:-4}"
    cmake --install "$work/experimental-build"
fi
HEIF_P18_GRID_OUTPUT="$samples" cargo test --locked -p heif-avif -p heif-heic --features encode --lib p182
cargo test --locked -p heif-core --test pair tile_edits
cargo build --locked -p heif-core --example p213_tiles
python3 benchmarks/c-api/p213_tiles.py --prefix "$prefix" --rust "$rust" \
    --samples "$samples" --editor "${CARGO_TARGET_DIR:-target}/debug/examples/p213_tiles" \
    --experimental "$exp" --output "$reports/tiles.csv"
python3 benchmarks/c-api/p214_icc.py --prefix "$prefix" --rust "$rust" --output "$reports/icc.csv"
