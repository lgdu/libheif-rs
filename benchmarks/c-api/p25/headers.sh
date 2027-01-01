#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use stock headers, both visibility profiles and two real static builds.
set -euo pipefail
cd "$(dirname "$0")/../../.."
ulimit -c 0
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
work=$(realpath -m "${C_API_WORK:-target/c-api}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
U="$PWD/target/libheif-bench/libheif-1.23.7"
de=$(realpath "${DE265_PREFIX:-$work/de265}")
export PKG_CONFIG_PATH="$de/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
export LIBRARY_PATH="$de/lib:${LIBRARY_PATH:-}"
export LD_LIBRARY_PATH="$de/lib:${LD_LIBRARY_PATH:-}"
export P25_REPORT="$work/p25"
mkdir -p "$P25_REPORT"
b=$(mktemp -d "$work/headers.XXXXXXXX")
trap 'rm -rf -- "$b"' EXIT
lib="$b/build"
export P25_ABI="$b"
(
for variant in static experimental public plain hidden; do
  so=ON; reduced=OFF; experimental=ON; storage=OFF
  case $variant in
    hidden) reduced=ON; storage=ON;;
    static) so=OFF; reduced=ON;;
    experimental) ;;
    public) experimental=OFF;;
    plain) experimental=OFF; so=OFF; reduced=ON;;
  esac
  b="$P25_ABI/$variant"
  cmake -S "$U" -B "$b" -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_FLAGS_RELEASE="-O1 -DNDEBUG" -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_INSTALL_PREFIX="$b/inst" \
    -DBUILD_SHARED_LIBS="$so" -DWITH_REDUCED_VISIBILITY="$reduced" -DENABLE_EXPERIMENTAL_FEATURES="$experimental" \
    -DWITH_UNCOMPRESSED_CODEC="$storage" -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=OFF \
    -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF -DWITH_X265=ON -DWITH_X265_PLUGIN=OFF \
    -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF -DWITH_AOM_ENCODER=ON -DWITH_AOM_ENCODER_PLUGIN=OFF \
    -DWITH_AOM_DECODER=OFF -DWITH_LIBSHARPYUV=OFF -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF
  cmake --build "$b" --target heif --parallel "${JOBS:-4}"

done
)
for hidden in ON OFF; do
  for feature in ON OFF; do
    out="$b/rust-$hidden-$feature"
    sharp=ON
    if [[ $hidden-$feature == OFF-OFF ]]; then sharp=OFF; fi
    cmake -S . -B "$out/b" -DCMAKE_BUILD_TYPE=Debug -DCARGO_TARGET_DIR="$lib" \
      -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_INSTALL_PREFIX="$out/inst" -DLIBHEIF_SOURCE="$U" \
      -DWITH_EXAMPLES=OFF -DBUILD_SHARED_LIBS=ON -DBUILD_STATIC_LIBS="$hidden" \
      -DWITH_LIBSHARPYUV="$sharp" -DWITH_REDUCED_VISIBILITY="$hidden" -DWITH_EXPERIMENTAL_IMAGE_API="$feature"
    cmake --build "$out/b" --parallel "${JOBS:-4}"
    cmake --install "$out/b" | tail -2
  done
done
python3 benchmarks/c-api/p25/config_probe.py "$U" "$prefix" "$b" \
  "$b/rust-ON-OFF/inst/lib" "$b/rust-OFF-OFF/inst/lib" "$b/hidden/libheif"
python3 benchmarks/c-api/p25/header_profile.py "$U" "$prefix" "$b" "$b/hidden/libheif"
python3 benchmarks/c-api/p25/disabled.py "$U" "$prefix" "$b/rust-ON-OFF/inst/lib" "$b"
