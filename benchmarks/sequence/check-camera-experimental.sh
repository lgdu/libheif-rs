#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux, CMake Unix Makefiles. Keep the default release oracle untouched.
set -euo pipefail
cd "$(dirname "$0")/../.."
src="${HEIF_SOURCE:-$PWD/target/libheif-bench/libheif-1.23.7}"
work="${SEQUENCE_WORK:-$PWD/target/sequence-interop}"
dest="${CAMERA_WORK:-$work/camera-experimental}"
test -e "$src/libheif/api/libheif/heif_experimental.cc"
test -x "$work/rust"
mkdir -p "$dest"
cmake -S "$src" -B "$dest/exp" -G 'Unix Makefiles' -DCMAKE_BUILD_TYPE=Release \
    -DENABLE_EXPERIMENTAL_FEATURES=ON -DCMAKE_INSTALL_PREFIX="$dest/extra" -DCMAKE_INSTALL_LIBDIR=lib \
    -DBUILD_SHARED_LIBS=ON -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF \
    -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=OFF \
    -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF -DWITH_X265=ON -DWITH_X265_PLUGIN=OFF \
    -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF -DWITH_AOM_ENCODER=ON -DWITH_AOM_ENCODER_PLUGIN=OFF \
    -DWITH_AOM_DECODER=OFF -DWITH_LIBSHARPYUV=OFF -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF
cmake --build "$dest/exp" --parallel "${JOBS:-2}"
cmake --install "$dest/exp"
# The position and world-ID getters are hidden even in an experimental shared
# build. Link the probe against the unmodified object files for this build.
mapfile -d '' objects < <(find "$dest/exp/libheif/CMakeFiles/heif.dir" -name '*.o' -print0)
"${CXX:-c++}" -std=c++17 -O2 -Wall -Wextra -DCHECK_EXPERIMENTAL_CAMERA \
    -DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1 -I"$dest/extra/include" \
    benchmarks/sequence/reference.cc "${objects[@]}" -pthread \
    $(pkg-config --libs x265 libde265 dav1d aom) -o "$dest/reference"
install -m755 "$work/rust" "$dest/rust"
python3 benchmarks/sequence/calibration.py --work "$dest" --check
