#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build both sides of the Linux RGB8 comparison outside the system prefix.
set -euo pipefail
cd "$(dirname "$0")/../.."
root=$PWD
base="$root/target/heic-public/stack"
jobs=${JOBS:-2}
[[ $jobs =~ ^[1-9][0-9]*$ ]]
unset LD_PRELOAD LD_AUDIT CARGO_BUILD_TARGET
export CARGO_BUILD_JOBS="$jobs"
mkdir -p "$root/target/heic-public"
mkdir "$base"
cd "$base"

fetch() {
  local archive="$1-$2.tar.gz"
  curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 \
    "https://github.com/strukturag/$1/releases/download/v$2/$archive" -o "$archive"
  printf '%s  %s\n' "$3" "$archive" | sha256sum -c -
  tar -xzf "$archive"
}

# A minimal runner might only have CMake and a C/C++ toolchain.
if ! command -v pkg-config >/dev/null; then
  curl -fsSL --retry 3 https://distfiles.ariadne.space/pkgconf/pkgconf-2.3.0.tar.xz -o pkgconf.tar.xz
  echo '3a9080ac51d03615e7c1910a0a2a8df08424892b5f13b0628a204d3fcce0ea8b  pkgconf.tar.xz' | sha256sum -c -
  tar -xJf pkgconf.tar.xz
  (cd pkgconf-2.3.0 && ./configure --prefix="$base/pkgconf" --disable-shared --enable-static &&
   make -j"$jobs" && make install)
  ln -sf pkgconf "$base/pkgconf/bin/pkg-config"
  export PATH="$base/pkgconf/bin:$PATH"
fi
fetch libde265 1.1.3 554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905
fetch libheif 1.23.7 f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475
rev=89767a9ef380b480f34fd1abb15bbbe7db4f7ecd
git init -q libde265-rs
git -C libde265-rs fetch --no-tags --depth=1 https://github.com/lgdu/libde265-rs.git "$rev"
git -C libde265-rs -c core.autocrlf=false checkout -q --detach "$rev"
[[ $(git -C libde265-rs rev-parse HEAD) == "$rev" ]]

common=(-DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON -DCMAKE_INSTALL_LIBDIR=lib
        -DCMAKE_INSTALL_INCLUDEDIR=include -DCMAKE_INSTALL_PREFIX="$base/native")
cmake -S libde265-1.1.3 -B de265-build "${common[@]}" -DENABLE_SIMD=ON \
  -DENABLE_DECODER=OFF -DENABLE_ENCODER=OFF -DENABLE_SDL=OFF
cmake --build de265-build --parallel "$jobs"
cmake --install de265-build
export CMAKE_PREFIX_PATH="$base/native" PKG_CONFIG_PATH="$base/native/lib/pkgconfig"
export LD_LIBRARY_PATH="$base/native/lib" LIBRARY_PATH="$base/native/lib"
pkg-config --exact-version=1.1.3 libde265
cmake -S libheif-1.23.7 -B heif-build "${common[@]}" \
  -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF \
  -DENABLE_PLUGIN_LOADING=OFF -DENABLE_MULTITHREADING_SUPPORT=ON -DENABLE_PARALLEL_TILE_DECODING=ON \
  -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF -DWITH_X265=OFF -DWITH_DAV1D=OFF \
  -DWITH_AOM_ENCODER=OFF -DWITH_AOM_DECODER=OFF -DWITH_LIBSHARPYUV=OFF
cmake --build heif-build --parallel "$jobs"
cmake --install heif-build
pkg-config --exact-version=1.23.7 libheif
CARGO_TARGET_DIR="$base/sdk" sh libde265-rs/tools/build-c-api.sh
HEIF_PREFIX="$base/native" bash "$root/benchmarks/heic-public/build.sh"
