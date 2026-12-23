#!/usr/bin/env bash
set -eu -o pipefail
base=$(pwd)
if [ ! -e libde265-1.1.3.tar.gz ]; then
  curl -fL --retry 3 https://github.com/strukturag/libde265/releases/download/v1.1.3/libde265-1.1.3.tar.gz -o libde265-1.1.3.tar.gz
fi
echo '554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905  libde265-1.1.3.tar.gz'|sha256sum -c
tar xf libde265-1.1.3.tar.gz
cmake -S libde265-1.1.3 -B de265-build -DCMAKE_BUILD_TYPE=Release -DCMAKE_EXPORT_COMPILE_COMMANDS=ON \
  -DCMAKE_INSTALL_PREFIX="$base/de265-install" -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_INSTALL_INCLUDEDIR=include \
  -DBUILD_SHARED_LIBS=ON -DENABLE_DECODER=OFF -DENABLE_ENCODER=OFF -DENABLE_SDL=OFF \
  -DENABLE_SIMD=ON -DENABLE_AVX2=ON -DENABLE_AVX512=ON
cmake --build de265-build --parallel "${JOBS:-4}"
cmake --install de265-build
