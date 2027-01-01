#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use the same conditional dependencies and library selections as P23.
set -euo pipefail
cd "$(dirname "$0")/../../.."
src="$PWD/benchmarks/c-api/p24"
ref="$PWD/target/libheif-bench/libheif-1.23.7"
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
out=$(realpath -m "${P24_REPORT:-target/conditional/p24}")
mkdir -p "$out"
run=$(mktemp -d "$out/optional.XXXXXXXX")
trap 'rm -rf -- "$run"' EXIT
export P24_REPORT="$out" P235_REPORT="$out" P235_REF="$prefix/lib" P235_WORK="$run"
export PYTHONPATH="$src/../p235:${PYTHONPATH:-}"
crates=(core pixels heic avif)
flags=()
features=heif-heic/kvazaar,heif-avif/rav1e,heif-avif/svt
case ${1:-} in
    --svt4)
        # Keep the Debian 13 plugin build and its controls intact. This
        # second encoder must use one header and library version throughout.
        svt="$run/svt"
        mkdir -p "$svt/src"
        curl -fsSL --retry 3 https://deb.debian.org/debian/pool/main/s/svt-av1/svt-av1_4.3.0+dfsg.orig.tar.xz \
            -o "$svt/svt.tar.xz"
        echo "6169e88df356c6c0ffaa913787a90fda49dff607f17048ea9d83a4094590efa8  $svt/svt.tar.xz" | sha256sum -c -
        tar xf "$svt/svt.tar.xz" --strip-components=1 -C "$svt/src"
        cmake -S "$svt/src" -B "$svt/build" -DCMAKE_INSTALL_PREFIX="$svt" -DCMAKE_INSTALL_LIBDIR=lib \
            -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_FLAGS_RELEASE="-O1 -DNDEBUG" -DBUILD_SHARED_LIBS=ON \
            -DBUILD_APPS=OFF -DCOMPILE_C_ONLY=ON -DSVT_AV1_LTO=OFF
        cmake --build "$svt/build" --parallel "${JOBS:-3}" --target install
        export PKG_CONFIG_PATH="$svt/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
        export LD_LIBRARY_PATH="$svt/lib:${LD_LIBRARY_PATH:-}"
        export CARGO_TARGET_DIR="$svt/cargo"
        # Some pkg-config roots ship several codecs including the older SVT.
        export RUSTFLAGS="-Lnative=$svt/lib ${RUSTFLAGS:-}"
        flags+=(-L "native=$svt/lib")
        pkg-config --exact-version=4.3.0 SvtAv1Enc
        ;;
    "")
        : "${AVC_WORK:?AVC oracle}" "${J2K_WORK:?JPEG 2000 oracle}"
        export AVC_WORK="$(realpath "$AVC_WORK")" J2K_WORK="$(realpath "$J2K_WORK")"
        crates+=(avc j2k)
        flags+=(--cfg p24_codecs)
        features+=,heif-avc/ffmpeg,heif-avc/x264,heif-j2k/ffmpeg,heif-j2k/openjph
        ;;
    *) exit 2 ;;
esac
lib=$(realpath -m "${CARGO_TARGET_DIR:-target}/debug")
packages=(-p heif-capi)
for i in "${crates[@]}"; do packages+=(-p "heif-$i"); done
cargo build --locked "${packages[@]}" --features "$features"
mkdir "$run/rust"
ln -s "$lib/libheif.so" "$run/rust/libheif.so.1"
args=(-L "dependency=$lib" -L "dependency=$lib/deps")
for dir in "$lib"/build/*/*/out; do
    if [[ -d "$dir" ]]; then args+=(-L "dependency=$dir"); fi
done
for i in "${crates[@]}"; do args+=(--extern "heif_$i=$lib/libheif_$i.rlib"); done
rustc --edition=2024 "${flags[@]}" "${args[@]}" "$src/lossless.rs" -o "$run/lossless"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
    "$src/../p235/probe.c" -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" \
    -lheif -ldl -o "$run/probe"
if [[ ${1:-} == --svt4 ]]; then
    ldd "$run/lossless" | tee "$run/linked"
    grep -F "libSvtAv1Enc.so.4 => $svt/lib/" "$run/linked"
    P24_REPORT="$run" python3 "$src/lossless.py" --optional
    cp "$run/p24-lossless-alt.csv" "$out/p24-lossless-svt4.csv"
    exit 0
fi
python3 "$src/lossless.py" --optional
s233="$PWD/benchmarks/sequence/p233"
c++ -std=c++17 -O2 -I"$AVC_WORK/oracle" -I"$ref/libheif/api" -I"$ref/include" \
    "$s233/../p216/read.cc" -L"$AVC_WORK/oracle/libheif" \
    -Wl,-rpath-link,"$AVC_WORK/oracle/libheif:$LD_LIBRARY_PATH" -lheif -o "$run/read"
cc -Wall -Wextra -Werror -std=c11 "$s233/openjpeg.c" $(pkg-config --libs --cflags libopenjp2) -o "$run/openjpeg"
c++ -std=c++17 -Wall -Wextra -Werror -O2 "$s233/levels.cc" $(pkg-config --cflags --libs openjph) -o "$run/levels"
python3 "$src/reversible.py"
rustc --edition=2024 "${args[@]}" "$src/../p25/phase.rs" -o "$run/phase"
P25_REPORT="$out" PYTHONPATH="$src:$PYTHONPATH" python3 "$src/../p25/phase.py"
