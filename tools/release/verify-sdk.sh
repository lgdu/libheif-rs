#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run on the target architecture in a new process with normal loader settings.
set -euo pipefail
cd "$(dirname "$0")"
export LC_ALL=C
decoder="$PWD/libde265-rs/lib/libde265.so.0"
test "$(readlink lib/libheif.so)" = libheif.so.1
test -s lib/libheif.a
test -s lib/pkgconfig/libheif-static.pc
test -s lib/cmake/libheif/libheif-config.cmake
ar t lib/libheif.a > /dev/null
test "$(readlink libde265-rs/lib/libde265.so)" = libde265.so.0
sha256sum --check --quiet SHA256SUMS
readelf -dW lib/libheif.so.1 | grep -F '(RUNPATH)' | grep -F '[$ORIGIN/../libde265-rs/lib]'
resolved=$(ldd "$PWD/lib/libheif.so.1")
if grep -q 'not found' <<< "$resolved"; then echo "$resolved" >&2; exit 1; fi
path=$(sed -nE 's/^[[:space:]]*libde265\.so\.0 => (.+) \(0x[[:xdigit:]]+\)$/\1/p' <<< "$resolved")
if [[ ! "$path" -ef "$decoder" ]]; then
    echo "Unexpected HEIC decoder: $path. Check LD_LIBRARY_PATH and LD_PRELOAD." >&2
    exit 1
fi
(cd libde265-rs && sha256sum --check --quiet SHA256SUMS)
echo "Verified libde265-rs v0.1.2: $(realpath "$path")"
