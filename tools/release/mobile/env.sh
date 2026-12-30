#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Sourced by the builders. Never use the checkout or a device as scratch space.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
source_rev=01c85ceff4198390a5a6677d9bde9c36bb3ab548
sdk=libheif-rs-0.2.0
api=24
ios_min=14.0
jobs=${JOBS:-4}
: "${MOBILE_WORK:?set MOBILE_WORK to a dedicated build directory}"
mkdir -p "$MOBILE_WORK"
work=$(cd "$MOBILE_WORK" && pwd)
case "$work" in *" "*|*"'"*) echo "Use a build path without spaces or quotes" >&2; exit 2;; esac
src=$work/$sdk
upstream=$work/libheif-1.23.7
decoder=$work/libde265-rs-0.1.2
cache=$work/cache
out=$work/dist
export CARGO_INCREMENTAL=0
export CARGO_BUILD_JOBS="$jobs"
case $(uname -s) in
    Darwin) digest=(shasum -a 256);;
    Linux) digest=(sha256sum);;
    *) echo "Build on Linux or macOS" >&2; exit 1;;
esac
