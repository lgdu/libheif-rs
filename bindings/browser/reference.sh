#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Sourced by build.sh inside a subshell. Build the original JS plugin,
# including its Emscripten filter settings, against the native C++ decoder.
cd "$work"
unset PKG_CONFIG_PATH LIBRARY_PATH CMAKE_PREFIX_PATH
export PKG_CONFIG_LIBDIR="$work/oracle/lib/pkgconfig"
mkdir -p reference
emcmake cmake -S libde265-1.1.3 -B reference-de265 \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$work/oracle" \
    -DBUILD_SHARED_LIBS=OFF -DENABLE_SIMD=OFF -DENABLE_DECODER=OFF -DENABLE_ENCODER=OFF -DENABLE_SDL=OFF
cmake --build reference-de265 --parallel "${JOBS:-3}"
cmake --install reference-de265
emcmake cmake -S "$source_dir" -B reference-heif \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$work/oracle" \
    -DBUILD_SHARED_LIBS=OFF -DENABLE_MULTITHREADING_SUPPORT=OFF -DENABLE_PLUGIN_LOADING=OFF \
    -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DBUILD_TESTING=OFF -DWITH_DAV1D=OFF \
    -DWITH_X265=OFF -DWITH_AOM_ENCODER=OFF -DWITH_AOM_DECODER=OFF \
    -DWITH_LIBDE265=ON -DLIBDE265_INCLUDE_DIR="$work/oracle/include" \
    -DLIBDE265_LIBRARY="$work/oracle/lib/libde265.a"
cmake --build reference-heif --target heif --parallel "${JOBS:-3}"
em++ -Wl,--whole-archive reference-heif/libheif/libheif.a -Wl,--no-whole-archive \
    oracle/lib/libde265.a "${link[@]}" -o reference/libheif.js
