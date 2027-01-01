#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Assemble a relocatable Linux SDK. Keep the official decoder intact, including
# its license notices, C headers and the libde265.so -> libde265.so.0 link.
set -euo pipefail
umask 022
cd "$(dirname "$0")/../.."
export LC_ALL=C
arch=$(uname -m)
[[ $(uname -s) == Linux && "$arch" =~ ^(x86_64|aarch64)$ ]]
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
revision=${HEIF_REVISION:-$(git rev-parse HEAD)}
[[ "$revision" =~ ^[0-9a-f]{40}$ && "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
name="libheif-rs-$version-linux-$arch-gnu-sdk"
out=$(realpath -m "${1:-target/dist}")
cache=$(realpath -m "${HEIF_SDK_CACHE:-target/release-cache}")
mkdir -p "$out" "$cache" target
work=$(mktemp -d "$PWD/target/sdk.XXXXXXXX")
sdk="$work/$name"
decoder="$sdk/libde265-rs"
mkdir -p "$sdk/include/libheif" "$sdk/lib/pkgconfig" "$decoder"

fetch() {
    local project=$1 tag=$2 file=$3 sha=$4
    if [[ ! -f "$cache/$file" ]]; then
        curl --proto '=https' --proto-redir '=https' --retry 3 -fsSL \
          "https://github.com/$project/releases/download/$tag/$file" -o "$work/$file"
        echo "$sha  $work/$file" | sha256sum -c -
        cp "$work/$file" "$cache/$file"
    fi
    echo "$sha  $file" >> "$sdk/INPUTS.sha256"
    (cd "$cache" && echo "$sha  $file" | sha256sum -c -)
}

case "$arch" in
    aarch64) hash=69666f6a7d2c6d02f7402ff9358735930c6e44edf814d47d02d12f0d1ca59007 ;;
    x86_64)  hash=dcfaee946db0e0bc428300e990da009edb6b81cccef76c3a73b21a01ccfd5233 ;;
esac
binary="libde265-rs-0.1.2-linux-$arch-gnu-sdk.tar.gz"
source=libde265-rs-0.1.2-source.tar.gz
fetch lgdu/libde265-rs v0.1.2 "$binary" "$hash"
fetch lgdu/libde265-rs v0.1.2 "$source" a41c473ed8d1bc76129a64f41fc9068251f5974214fe7a77a97cf99e0cc0bd4c
fetch strukturag/libheif v1.23.7 libheif-1.23.7.tar.gz f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475
tar -xzf "$cache/$binary" -C "$decoder" --strip-components=1
(cd "$decoder" && sha256sum -c SHA256SUMS)
cp "$cache/$source" "$sdk/"
tar -xzf "$cache/libheif-1.23.7.tar.gz" -C "$work" libheif-1.23.7/{libheif/api,COPYING}
upstream="$work/libheif-1.23.7"
headers="$upstream/libheif/api/libheif"
for file in "$headers"/*.h; do
    case ${file##*/} in heif_experimental.h|heif_emscripten.h) continue ;; esac
    cp "$file" "$sdk/include/libheif/"
done
sed -e 's/@PROJECT_VERSION_MAJOR@/1/g' -e 's/@PROJECT_VERSION_MINOR@/23/g' \
    -e 's/@PROJECT_VERSION_PATCH@/7/g' -e 's|@PLUGIN_DIRECTORY@|/usr/local/lib/libheif|g' \
    "$headers/heif_version.h.in" > "$sdk/include/libheif/heif_version.h"

export PKG_CONFIG_PATH="$decoder/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
pkg-config --exact-version=1.1.3 libde265
test "$(realpath "$(pkg-config --variable=libdir libde265)")" = "$decoder/lib"
# A private target directory keeps native search paths from previous builds out.
# DT_RUNPATH selects the companion library without changing process-wide paths.
unset HEIF_RS_DISABLED HEIF_RS_SHARPYUV_DIR HEIF_RS_STATIC_SHARPYUV
# Decode-only processes need neither the HEVC nor the AV1 encoder.
# Link arguments apply to the final ELF shared library, never to libheif.a.
encoder=$(bash tools/release/x265-runtime.sh "$work/x265-runtime.o")
aom=$(bash tools/release/aom-runtime.sh "$work/aom-runtime.o")
link=(-C "link-arg=$work/x265-runtime.o" -C "link-arg=-Wl,--wrap=$encoder")
link+=(-C "link-arg=$work/aom-runtime.o" -C "link-arg=-Wl,$aom")
# Ubuntu 24.04 supports packed relative relocations. Retain the standard
# format on older GNU systems whose dynamic loader does not support RELR.
if [[ $(getconf GNU_LIBC_VERSION) =~ ^glibc\ 2\.([0-9]+)$ ]] && (( BASH_REMATCH[1] >= 36 )); then
    link+=(-C link-arg=-Wl,-z,pack-relative-relocs)
fi
# Keep the still reader on adjacent executable pages in the shared SDK.
# rustup ships the same LLD with both supported host toolchains. Use the
# normal system linker and layout for distributions that omit it.
layout=default
lld="$(rustc --print target-libdir)/../bin/gcc-ld"
if [[ -x "$lld/ld.lld" ]]; then
    layout=still
    export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-Csymbol-mangling-version=v0"
    # One codegen unit for the C adapter reduces duplicated glue code. The
    # pixel kernels and codec dependencies retain their normal profiles.
    link+=(-C codegen-units=1 -C "link-arg=-B$lld" -C link-arg=-fuse-ld=lld
           -C "link-arg=-T$PWD/tools/release/still.ld")
fi
cargo rustc --release --locked -p heif-capi --target-dir "$work/build" --lib --crate-type cdylib -- \
    "${link[@]}" \
    -C 'link-arg=-Wl,--enable-new-dtags,-rpath,$ORIGIN/../libde265-rs/lib'
if [[ $layout == still ]]; then
    readelf -SW "$work/build/release/libheif.so" | grep -F '.text.heif_still ' >/dev/null
fi
# Preserve the sources and license texts of statically linked Rust dependencies.
# The release build has already fetched everything in this workspace lockfile.
if [[ -n "${HEIF_SDK_VENDOR:-}" ]]; then
    python3 tools/release/offline-vendor.py "$HEIF_SDK_VENDOR" "$sdk/rust-dependencies"
else
    cargo vendor --locked --offline --versioned-dirs "$sdk/rust-dependencies" >/dev/null
fi
test -s "$sdk/rust-dependencies/alloc-no-stdlib-2.0.4/LICENSE"
for notice in LICENSE NOTICE PATENTS; do
    test -s "$sdk/rust-dependencies/sharpyuv-rs-0.1.0/$notice"
done
cp "$work/build/release/libheif.so" "$sdk/lib/libheif.so.1"
ln -s libheif.so.1 "$sdk/lib/libheif.so"
cp LICENSE COPYING "$sdk/"
cp "$upstream/COPYING" "$sdk/COPYING.libheif"
cp benchmarks/c-api/p171_select.c "$sdk/select-decoder.c"
cp tools/release/README.md tools/release/verify-sdk.sh "$sdk/"
# Match the CMake SDK. Private header objects are linkable from archives
# without changing the reduced-visibility ELF ABI or the encoder wrappers.
cargo rustc --release --locked -p heif-capi --target-dir "$work/build" \
    --lib --crate-type staticlib --features header-exports
cp "$work/build/release/libheif.a" "$sdk/lib/"
cmake -DHEIF_SDK="$sdk" -DHEIF_BUNDLED_DE265=ON -P cmake/ProviderPackage.cmake
echo "$revision" > "$sdk/COMMIT"
readelf -dW "$sdk/lib/libheif.so.1" | grep NEEDED > "$sdk/NEEDED"
if grep -Eq 'lib(x265|aom)\.so' "$sdk/NEEDED"; then
    echo "An encoder was linked eagerly" >&2
    exit 1
fi
nm -gu "$sdk/lib/libheif.a" 2>/dev/null | grep -w "$encoder" >/dev/null
nm -gu "$sdk/lib/libheif.a" 2>/dev/null | grep -w aom_codec_av1_cx >/dev/null
if grep -qi libsharpyuv "$sdk/NEEDED"; then
    echo "Unexpected native SharpYUV dependency" >&2
    exit 1
fi
{
    echo "libheif-rs $version Linux $arch GNU"
    echo "libheif 1.23.7 headers and C ABI"
    echo "Shared library page layout: $layout"
    echo "HEIC: libde265-rs v0.1.2 (libde265.so.0, ABI 1.1.3)"
    echo "HEVC encoding: libx265.so.${encoder#x265_api_get_} (on demand in libheif.so.1)"
    echo "AV1 encoding: $(cat "$work/aom-runtime.o.soname") (on demand in libheif.so.1)"
    grep -F 'git+https://github.com/lgdu/sharpyuv-rs.git' Cargo.lock
    rustc -Vv
    cc -dumpfullversion
    sha256sum Cargo.lock
    for lib in aom dav1d x265; do
        echo "$lib $(pkg-config --modversion "$lib")"
    done
} > "$sdk/BUILD.txt"
(
    cd "$sdk"
    find . -type f ! -path ./SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
    bash verify-sdk.sh
)
tar --sort=name --owner=0 --group=0 --numeric-owner --mode=u+rwX,go+rX,go-w --mtime=@0 \
    -czf "$work/$name.tar.gz" -C "$work" "$name"
mv "$work/$name.tar.gz" "$out/"
echo "$out/$name.tar.gz"
