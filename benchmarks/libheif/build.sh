#!/usr/bin/env bash
# Build the reference in isolation. No global install, plugin search or Rust linkage.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root="$here/../../target/libheif-bench"
version=1.23.7
digest=f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475
archive="libheif-$version.tar.gz"

if [[ $(uname -s) != Linux ]]; then
    echo "The benchmark measures Linux wait4 RSS in KiB. Use a Linux host." >&2
    exit 1
fi
pkg-config --print-errors --exists libde265 x265 dav1d aom
mkdir -p "$root"
cd "$root"
if [[ ! -f $archive ]]; then
    curl --fail --location --retry 3 "https://github.com/strukturag/libheif/releases/download/v$version/$archive" -o "$archive.part"
    mv "$archive.part" "$archive"
fi
printf '%s  %s\n' "$digest" "$archive" | sha256sum --check
tar -xzf "$archive"
extra=()
if [[ ${HEIF_SEPARATE_ROUNDING:-0} == 1 ]]; then extra+=(-DCMAKE_CXX_FLAGS=-ffp-contract=off); fi
cmake -S "libheif-$version" -B build "${extra[@]}" -DCMAKE_BUILD_TYPE=Release -DCMAKE_EXPORT_COMPILE_COMMANDS=ON \
    -DCMAKE_INSTALL_PREFIX="$PWD/install" -DCMAKE_INSTALL_LIBDIR=lib \
    -DBUILD_SHARED_LIBS=ON -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF \
    -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=OFF \
    -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF -DWITH_X265=ON -DWITH_X265_PLUGIN=OFF \
    -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF -DWITH_AOM_ENCODER=ON -DWITH_AOM_ENCODER_PLUGIN=OFF \
    -DWITH_AOM_DECODER=OFF -DWITH_LIBSHARPYUV=OFF \
    -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF
cmake --build build --parallel "${JOBS:-4}"
cmake --install build
"${CXX:-c++}" -std=c++17 -O3 -DNDEBUG -Wall -Wextra -pedantic \
    "$here/worker.cc" -Iinstall/include -I"libheif-$version/libheif" \
    -Linstall/lib -Wl,-rpath,'$ORIGIN/install/lib' \
    -I"$(pkg-config --variable=includedir dav1d)" -L"$(pkg-config --variable=libdir dav1d)" \
    -lheif -ldav1d -o heif-worker
./heif-worker info
read -r -a codec_flags <<< "$(pkg-config --cflags --libs x265 libde265 aom dav1d)"
"${CXX:-c++}" -std=c++17 -O3 -DNDEBUG -Wall -Wextra -pedantic \
    "$here/codecs.cc" "${codec_flags[@]}" -o codec-worker
python3 "$here/build_meter.py"
