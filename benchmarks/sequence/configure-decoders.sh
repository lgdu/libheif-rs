#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Shared Linux plugin oracles. Keep the reference installation untouched.
set -euo pipefail
src=$1
b=$2
shift 2
pkg-config --exists libavcodec libavutil aom dav1d libde265 x265
cmake -S "$src" -B "$b" -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=ON \
  -DWITH_REDUCED_VISIBILITY=OFF -DBUILD_DOCUMENTATION=OFF -DWITH_EXAMPLES=OFF \
  -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=OFF -DWITH_UNCOMPRESSED_CODEC=ON \
  -DWITH_LIBDE265=ON -DWITH_X265=ON -DWITH_DAV1D=ON -DWITH_AOM_ENCODER=ON \
  -DWITH_AOM_DECODER=ON -DWITH_LIBSHARPYUV=OFF -DWITH_X264=OFF \
  -DWITH_OpenH264_DECODER=OFF -DWITH_FFMPEG_DECODER=ON \
  -DFFMPEG_avcodec_INCLUDE_DIR="$(pkg-config --variable=includedir libavcodec)" \
  -DFFMPEG_avutil_INCLUDE_DIR="$(pkg-config --variable=includedir libavutil)" \
  -DFFMPEG_avcodec_LIBRARY="$(pkg-config --variable=libdir libavcodec)/libavcodec.so" \
  -DFFMPEG_avutil_LIBRARY="$(pkg-config --variable=libdir libavutil)/libavutil.so" "$@"
