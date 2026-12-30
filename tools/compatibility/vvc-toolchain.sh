#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Isolated VVdeC compiler controls. Never replace the production library.
set -euo pipefail
cd "$(dirname "$0")/../.."
case "${1:?gcc or clang}" in
    gcc)   export CC=gcc-14 CXX=g++-14 ;;
    clang) export CC=clang-19 CXX=clang++-19 ;;
    *) exit 2 ;;
esac
root=$(realpath -m "${VVC_TOOLCHAINS:-target/vvc-toolchains}/$1")
mkdir -p "$root"
"$CXX" --version > "$root/compiler.txt"
head -1 "$root/compiler.txt"
cd "$root"
for release in 3.3.0 3.4.0-dev; do
    if [[ $release == 3.3.0 ]]; then
        rev=refs/tags/v3.3.0
        sha=8b09dbd3e3ea76972a6a2fb59e96b81a9c953f414e69f8a1b5a23eeca5bc2600
    else
        rev=87e001ab2f0620798143982fb32032834e5c8cd4
        sha=decd99b2374852b8643d7e66f029b0c12f25457328e6b52f8eedfe7d3ec7b39a
    fi
    archive="vvdec-$release.tar.gz"
    if [[ ! -f "$archive" ]]; then
        curl -qfsSL --proto '=https' --proto-redir '=https' --retry 3 \
            "https://codeload.github.com/fraunhoferhhi/vvdec/tar.gz/$rev" -o "$archive"
    fi
    echo "$sha  $archive" | sha256sum -c -
    for mode in default no-alias; do
        dir="$release-$mode"
        dst="$root/installed/$dir"
        flags="-O2 -DNDEBUG"
        if [[ $mode == no-alias ]]; then flags+=" -fno-strict-aliasing"; fi
        mkdir -p "$dir/src"
        tar xf "$archive" -C "$dir/src" --strip-components=1
        cmake -S "$dir/src" -B "$dir/build" -DCMAKE_INSTALL_PREFIX="$dst" \
            -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON \
            -DCMAKE_CXX_FLAGS_RELEASE="$flags" -DVVDEC_ENABLE_WERROR=OFF \
            -DVVDEC_ENABLE_LINK_TIME_OPT=OFF -DVVDEC_INSTALL_VVDECAPP=ON
        cmake --build "$dir/build" --target install --parallel "${JOBS:-3}"
        test -f "$dst/lib/libvvdec.so.3"
        test -x "$dst/bin/vvdecapp"
        printf '%s\n%s\n%s\n' "$rev" "$sha" "$flags" > "$dst/settings.txt"
    done
done
cp compiler.txt installed/
