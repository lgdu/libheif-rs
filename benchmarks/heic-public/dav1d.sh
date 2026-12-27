#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Extract matching Debian 12 headers and shared library locally, without dpkg installation.
set -euo pipefail
prefix=$(realpath "$1")
case "$(uname -m)" in
  x86_64) arch=amd64
    runtime=197f08108242177aeae4c04aac11825c39b7d18598191ab769f910687ccb387f
    dev=704f138bb24423e5c9f5734ef54be52281e67bc0f0674559cf31ed46f200e5f9 ;;
  aarch64) arch=arm64
    runtime=579c820b80ce3491143c411a342b3a222ce3a381c7c052e8c8501de5bace954f
    dev=d028921d5c35f8545d07b49698a88e6d06f7f05961e20efda797bafd245e9c88 ;;
  *) exit 2 ;;
esac
mkdir dav1d
for part in 6 -dev; do
    archive="libdav1d${part}_1.0.0-2+deb12u1_${arch}.deb"
    curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 \
        "https://deb.debian.org/debian/pool/main/d/dav1d/$archive" -o "$archive"
    hash=$runtime
    if [[ $part == -dev ]]; then hash=$dev; fi
    printf '%s  %s\n' "$hash" "$archive" | sha256sum -c -
    ar p "$archive" data.tar.xz | tar -xJ -C dav1d
done
cp -a dav1d/usr/include/dav1d "$prefix/include/"
cp -a dav1d/usr/lib/*/libdav1d.so* "$prefix/lib/"
sed -e "s|^prefix=.*|prefix=$prefix|" -e 's|^libdir=.*|libdir=${prefix}/lib|' \
    dav1d/usr/lib/*/pkgconfig/dav1d.pc > "$prefix/lib/pkgconfig/dav1d.pc"
pkg-config --exact-version=1.0.0 dav1d
