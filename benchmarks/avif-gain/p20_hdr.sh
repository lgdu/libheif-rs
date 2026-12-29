#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Native Linux only. Keep the shared codecs and all inputs in temporary storage.
set -euo pipefail
cd "$(dirname "$0")/../.."
root=$PWD
work=$(realpath "${1:?empty scratch directory}")
shift
[[ -d $work && ! -e $work/upstream && ! -e $work/bin ]]
umask 077
unset LD_PRELOAD LD_AUDIT RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_TARGET
export CARGO_BUILD_JOBS=${JOBS:-2} CARGO_INCREMENTAL=0 PYTHONDONTWRITEBYTECODE=1
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
export GAIN_WORK=$work UPSTREAM=$work/upstream CMAKE_GENERATOR="Unix Makefiles"
bench=$UPSTREAM/checkout/target/libheif-bench
av=$UPSTREAM/av1/usr
lib=$av/lib/$(uname -m)-linux-gnu
s=benchmarks/avif-gain
prep=benchmarks/heic-iso/src/Cargo.toml
python3 -c 'import sys,numpy; assert sys.version_info >= (3,11)'
cargo fetch --locked --manifest-path "$s/Cargo.toml"
cargo fetch --locked --manifest-path "$prep"
mkdir -p "$bench" "$UPSTREAM/downloads"
fetch() {
    local url=$1 hash=$2 file=${1##*/}
    curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 --max-time 180 "$url" -o "$file"
    printf '%s  %s\n' "$hash" "$file" | sha256sum -c -
}
deb() {
    local path=$1_${arch}.deb hash=$2
    if [[ $arch == arm64 ]]; then hash=$3; fi
    fetch "https://deb.debian.org/debian/pool/main/$path" "$hash"
    [[ $(dpkg-deb -f "${path##*/}" Architecture) == "$arch" ]]
    dpkg-deb -x "${path##*/}" "$UPSTREAM/av1"
}
case $(uname -m) in
    x86_64) arch=amd64; grep -qw avx2 /proc/cpuinfo ;;
    aarch64) arch=arm64; grep -qw asimd /proc/cpuinfo ;;
    *) exit 2 ;;
esac

cd "$UPSTREAM/downloads"
# The same released, SIMD-enabled binaries and headers as the original
# HDR benchmark. Do not rebuild, configure, patch or preload dav1d.
deb a/aom/libaom3_3.12.1-1+deb13u1 \
    743eec7c94ae30295bc557ebac3dfae948e7390e89a2743c585d56297e9d312e \
    552e2bd21772a39713a0c63e814039f558b355d048f0d0bfc4009658253cc1e9
deb a/aom/libaom-dev_3.12.1-1+deb13u1 \
    8cb41e9b8eb0b0b0f116c19e46328f6fa9a7d9df224310960a013ebb2ed8d311 \
    a533b91d03f23e57b2e79eabc9c01aa870c0fb90466fc746058bdd32d69592a4
deb d/dav1d/libdav1d7_1.5.1-1 \
    8c64de4465a8ae1ca23e1dada1dfc73d7b431540fd5ae18f21430928576d5b05 \
    bcb430fa4c5f05bc3fa4dd9f18b7b0498ec9701c23e83bf57a29996216c3a245
deb d/dav1d/libdav1d-dev_1.5.1-1 \
    c5d3cdd44e9ad4680d24c404f7b686759d29e9030d4f5d0deabb8792ec30a8ed \
    039a0949918c104e8cd3c93dcc25578f39d474f14e9ff490599d8296aec1bb62
sed -i "s|^prefix=/usr$|prefix=$av|" "$lib/pkgconfig/"{dav1d,aom}.pc
if ! command -v pkg-config >/dev/null; then
    fetch https://distfiles.ariadne.space/pkgconf/pkgconf-2.3.0.tar.xz \
        3a9080ac51d03615e7c1910a0a2a8df08424892b5f13b0628a204d3fcce0ea8b
    tar xf pkgconf-2.3.0.tar.xz
    (cd pkgconf-2.3.0 && ./configure --prefix="$UPSTREAM/pkgconf" --disable-shared --enable-static \
        && make -j"$CARGO_BUILD_JOBS" && make install)
    ln -s pkgconf "$UPSTREAM/pkgconf/bin/pkg-config"
    export PATH="$UPSTREAM/pkgconf/bin:$PATH"
fi
export PKG_CONFIG_PATH="$lib/pkgconfig" LD_LIBRARY_PATH="$lib" LIBRARY_PATH="$lib"
export CMAKE_PREFIX_PATH="$av" CPATH="$av/include"
pkg-config --exact-version=1.5.1 dav1d
pkg-config --exact-version=3.12.1 aom
fetch https://github.com/strukturag/libheif/releases/download/v1.23.7/libheif-1.23.7.tar.gz \
    f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475
tar xf libheif-1.23.7.tar.gz -C "$bench"
common=(-DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON -DCMAKE_INSTALL_LIBDIR=lib
        -DCMAKE_INSTALL_INCLUDEDIR=include)
cmake -S "$bench/libheif-1.23.7" -B "$bench/build" "${common[@]}" \
    -DCMAKE_INSTALL_PREFIX="$bench/install" -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF \
    -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DENABLE_PLUGIN_LOADING=OFF \
    -DENABLE_MULTITHREADING_SUPPORT=ON -DENABLE_PARALLEL_TILE_DECODING=ON \
    -DWITH_LIBDE265=OFF -DWITH_X265=OFF -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF \
    -DWITH_LIBSHARPYUV=OFF -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF \
    -DWITH_AOM_ENCODER=ON -DWITH_AOM_ENCODER_PLUGIN=OFF -DWITH_AOM_DECODER=OFF \
    -DAOM_LIBRARY:FILEPATH="$lib/libaom.so" -DAOM_INCLUDE_DIR:PATH="$av/include" \
    -DDAV1D_LIBRARY:FILEPATH="$lib/libdav1d.so" -DDAV1D_INCLUDE_DIR:PATH="$av/include"
cmake --build "$bench/build" --parallel "$CARGO_BUILD_JOBS"
cmake --install "$bench/build"
# Used only for reproducing the two original crops. No HEVC library
# is linked into either of the timed AV1 workers.
fetch https://github.com/strukturag/libde265/releases/download/v1.1.3/libde265-1.1.3.tar.gz \
    554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905
tar xf libde265-1.1.3.tar.gz
cmake -S libde265-1.1.3 -B "$UPSTREAM/crop-build" "${common[@]}" \
    -DCMAKE_INSTALL_PREFIX="$UPSTREAM/crop" -DENABLE_SIMD=ON \
    -DENABLE_DECODER=OFF -DENABLE_ENCODER=OFF -DENABLE_SDL=OFF
cmake --build "$UPSTREAM/crop-build" --parallel "$CARGO_BUILD_JOBS"
cmake --install "$UPSTREAM/crop-build"
cd "$root"
export LD_LIBRARY_PATH="$bench/install/lib:$lib:$UPSTREAM/crop/lib"
bash "$s/build.sh"
python3 "$s/layers_meter.py"
PKG_CONFIG_PATH="$UPSTREAM/crop/lib/pkgconfig:$PKG_CONFIG_PATH" \
    cargo build --manifest-path "$prep" --release --locked --offline \
      --target-dir "$work/cargo" --bin rust
cp "$work/cargo/release/rust" "$work/bin/heic-prepare"
ldd "$work/bin/heic-prepare" | grep -F "libde265.so.0 => $UPSTREAM/crop/lib/"
python3 -u "$s/p20_hdr.py" --work "$work" --download "$@" \
    --output "$work/hdr-$(uname -m).json"
