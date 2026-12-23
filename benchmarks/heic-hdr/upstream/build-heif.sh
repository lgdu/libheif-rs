#!/usr/bin/env bash
set -eu -o pipefail
base=$(pwd)
export CMAKE_PREFIX_PATH="$base/de265-install${CMAKE_PREFIX_PATH:+:$CMAKE_PREFIX_PATH}"
export PKG_CONFIG_PATH="$base/de265-install/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LD_LIBRARY_PATH="$base/de265-install/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LIBRARY_PATH="$base/de265-install/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
test "$(pkg-config --modversion libde265)" = 1.1.3
cd "${REPO_ROOT:-$base/checkout}"
benchmarks/libheif/build.sh
