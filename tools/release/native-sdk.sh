#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Stage a tested native CMake installation for a versioned SDK.
# The native codecs must be present on the target machine.
set -euo pipefail
cd "$(dirname "$0")/../.."
prefix=${1:?installed prefix}
upstream=${2:?libheif 1.23.7 source}
out=${3:?output directory}
mkdir -p "$out"
out=$(cd "$out" && pwd)
case $(uname -s) in
  Darwin)
    platform=macos-arm64
    test "$(uname -m)" = arm64
    test -s "$prefix/lib/libheif.dylib"
    codesign --verify --strict "$prefix/Frameworks/heif.framework"
    export COPYFILE_DISABLE=1
    hash=(shasum -a 256)
    ;;
  MINGW*|MSYS*)
    platform=windows-x86_64-gnu
    test "$(uname -m)" = x86_64
    test -s "$prefix/bin/heif.dll"
    test -s "$prefix/lib/libheif.dll.a"
    hash=(sha256sum)
    ;;
  *) exit 2 ;;
esac
test -s "$prefix/lib/libheif.a"
test -s "$prefix/include/libheif/heif.h"
test -s "$prefix/lib/pkgconfig/libheif-static.pc"
test -s "$prefix/lib/cmake/libheif/libheif-config.cmake"
revision=${HEIF_REVISION:-${GITHUB_SHA:-$(git rev-parse HEAD)}}
version=$(cargo metadata --offline --locked --no-deps --format-version 1 |
  python3 -c 'import json, sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "heif-capi"))')
[[ "$revision" =~ ^[0-9a-f]{40}$ && "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
name="libheif-rs-$version-$platform-sdk"
stage=$(mktemp -d "$out/native.XXXXXXXX")
sdk=$stage/$name
cp -R "$prefix" "$sdk"
echo "$revision" > "$sdk/COMMIT"
cp COPYING LICENSE Cargo.lock "$sdk/"
cp "$upstream/COPYING" "$sdk/COPYING.libheif"
cp tools/release/native.md "$sdk/README.md"
# Include the Rust dependencies, attribution and patents grant along with
# a pointer to the exact corresponding source tree of the library.
cargo vendor --offline --locked --versioned-dirs "$sdk/rust-dependencies" >/dev/null
for file in LICENSE NOTICE PATENTS; do
  test -s "$sdk/rust-dependencies/sharpyuv-rs-0.1.0/$file"
done
{
  echo "https://github.com/lgdu/libheif-rs/tree/$revision"
  echo "libheif 1.23.7 C ABI, $platform"
  echo "libheif-rs $version $platform"
  rustc -Vv
  cc --version
  for codec in libde265 x265 dav1d aom; do
    echo "$codec $(pkg-config --modversion "$codec")"
  done
} > "$sdk/BUILD"
(
  cd "$sdk"
  find . -type f ! -path ./SHA256SUMS -print0 | xargs -0 "${hash[@]}" | LC_ALL=C sort > SHA256SUMS
  "${hash[@]}" -c SHA256SUMS > /dev/null
)
tar -czf "$out/$name.tar.gz" -C "$stage" "$name"
(cd "$out" && "${hash[@]}" "$name.tar.gz" > SHA256SUMS && cat SHA256SUMS)
