#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Isolated native VVC libraries for the opt-in tests and reference build.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${VVC_WORK:-$PWD/target/vvc}"
mkdir -p "$work/deps"
cd "$work"
build() {
  local repo=$1 version=$2 hash=$3
  local name=${repo##*/}
  shift 3
  if [[ ! -f "$name.tar.gz" ]]; then
    curl --fail --location --retry 3 "https://codeload.github.com/$repo/tar.gz/refs/tags/$version" -o "$name.tar.gz"
  fi
  echo "$hash  $name.tar.gz" | sha256sum -c -
  mkdir -p "$name"
  tar xf "$name.tar.gz" -C "$name" --strip-components=1
  cmake -S "$name" -B "$name-build" -DCMAKE_INSTALL_PREFIX="$PWD/deps" \
    -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON \
    -DCMAKE_CXX_FLAGS_RELEASE="-O2 -DNDEBUG" "$@"
  cmake --build "$name-build" --target install --parallel "${JOBS:-3}"
}
case "${1:-all}" in
  all|vvdec|uvg266|vvenc) ;;
  *) echo "Usage: $0 [all|vvdec|uvg266|vvenc]" >&2; exit 2 ;;
esac
if [[ ${1:-all} == all || $1 == vvdec ]]; then
  build fraunhoferhhi/vvdec v3.3.0 8b09dbd3e3ea76972a6a2fb59e96b81a9c953f414e69f8a1b5a23eeca5bc2600 \
    -DVVDEC_LIBRARY_ONLY=ON -DVVDEC_ENABLE_WERROR=OFF -DVVDEC_ENABLE_LINK_TIME_OPT=OFF
fi
if [[ ${1:-all} == all || $1 == uvg266 ]]; then
  build ultravideo/uvg266 v0.8.1 9a2c68f94a1105058d1e654191036423d0a0fcf33b7e790dd63801997540b6ec -DBUILD_TESTS=OFF
fi
if [[ ${1:-all} == all || $1 == vvenc ]]; then
  build fraunhoferhhi/vvenc v1.14.0 dd43d061d59dbc0d9b9ae5b99cb40672877dd811646228938f065798939ee174 \
    -DVVENC_LIBRARY_ONLY=ON -DVVENC_ENABLE_WERROR=OFF -DVVENC_ENABLE_LINK_TIME_OPT=OFF
fi
