#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Pack the exact shared library used by the main comparison and test a relocated C client.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath "${C_API_WORK:-target/c-api}")
src=target/libheif-bench/libheif-1.23.7
prefix=target/libheif-bench/install
name="libheif-rs-p13-linux-$(uname -m)"
stage=$(mktemp -d "$work/stage.XXXXXXXX")
sdk=$stage/$name
mkdir -p "$sdk/lib/pkgconfig" "$sdk/include"
cp -R "$prefix/include/libheif" "$sdk/include/"
cp -L "$work/rust/libheif.so.1" "$sdk/lib/"
ln -s libheif.so.1 "$sdk/lib/libheif.so"
cp LICENSE COPYING benchmarks/c-api/p139.c "$sdk/"
cp "$src/COPYING" "$sdk/COPYING.libheif"
sed -i 's@^#define LIBHEIF_PLUGIN_DIRECTORY .*@#define LIBHEIF_PLUGIN_DIRECTORY "/usr/local/lib/libheif"@' "$sdk/include/libheif/heif_version.h"
git rev-parse HEAD > "$sdk/COMMIT"
readelf -d "$sdk/lib/libheif.so.1" | grep NEEDED > "$sdk/NEEDED"
# Record the exact dynamically resolved dependencies without embedding build paths.
{
    rustc -Vv
    cc -dumpfullversion
    sha256sum Cargo.lock
    for lib in aom dav1d x265; do
        printf '%s %s\n' "$lib" "$(pkg-config --modversion "$lib")"
    done
    echo "libheif 1.23.7 headers, libde265 1.1.3"
} > "$sdk/BUILD.txt"
ldd "$sdk/lib/libheif.so.1" > "$stage/loaded"
if grep -q 'not found' "$stage/loaded"; then cat "$stage/loaded" >&2; exit 1; fi
while read -r soname path; do
    hash=$(sha256sum "$path")
    printf '%s  %s\n' "${hash%% *}" "$soname"
done < <(awk '$2 == "=>" && $3 ~ /^\// {print $1, $3}' "$stage/loaded" | LC_ALL=C sort) > "$sdk/DEPENDENCIES.sha256"
test -s "$sdk/DEPENDENCIES.sha256"
cat > "$sdk/lib/pkgconfig/libheif.pc" <<'PC'
prefix=${pcfiledir}/../..
libdir=${prefix}/lib
includedir=${prefix}/include

Name: libheif
Description: libheif-rs Linux development candidate, explicit plugins
URL: https://github.com/lgdu/libheif-rs
Version: 1.23.7
Libs: -L${libdir} -lheif
Cflags: -I${includedir}
PC
cat > "$sdk/README.md" <<'DOC'
# libheif-rs Linux development candidate

This build targets the stable libheif 1.23.7 C ABI. It uses explicit plugin loading.
See COMMIT for the Rust source revision and NEEDED for shared library dependencies.
BUILD.txt lists the toolchain and codec versions. DEPENDENCIES.sha256 records the
resolved runtime libraries on the build host for comparison. The codecs are separate. Use an isolated directory and check the dependencies with ldd.
The upstream development headers include declarations outside the 466 supported symbols.
See docs/c-abi-excluded.csv in the source tree for exclusions.

```sh
export PKG_CONFIG_PATH="$PWD/lib/pkgconfig"
export LD_LIBRARY_PATH="$PWD/lib:${LD_LIBRARY_PATH:-}"
cc -std=c11 p139.c $(pkg-config --libs --cflags libheif) -o sample
./sample write mask.heif
./sample read mask.heif
```
DOC
(
    cd "$sdk"
    find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
)
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$(git log -1 --format=%ct)" \
    -czf "$work/$name.tar.gz" -C "$stage" "$name"
dest=$(mktemp -d "$work/moved.XXXXXXXX")
tar xf "$work/$name.tar.gz" -C "$dest"
cd "$dest/$name"
sha256sum -c SHA256SUMS
export PKG_CONFIG_PATH="$PWD/lib/pkgconfig" LD_LIBRARY_PATH="$PWD/lib:${LD_LIBRARY_PATH:-}"
read -ra flags <<<"$(pkg-config --libs --cflags libheif)"
cc -std=c11 p139.c "${flags[@]}" -o sample
ldd ./sample | grep -F "libheif.so.1 => $PWD/lib/"
./sample write mask.heif
./sample read mask.heif
