#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Rebuild the conditional suite's separate reference configurations on native Debian 13.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ $(uname -sm) == "Linux aarch64" ]]
deps=$PWD/target/conditional-deps
src=$PWD/target/libheif-bench/libheif-1.23.7
w=$PWD/target/conditional-oracles
b=$w/oracle
export JPEG_WORK=$w J2K_WORK=$w AVC_WORK=$w CODEC_TEST_WORK=$w UNCOMPRESSED_WORK=$w
export EIGHT_BIT_LIBS="$deps/x265/deps/lib:$deps/aom/deps/lib"
for dir in "$deps"/{vvdec,vvenc,uvg266}/deps "$PWD/target/c-api/de265"; do
    export LD_LIBRARY_PATH="$dir/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    export PKG_CONFIG_PATH="$dir/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
    export CMAKE_PREFIX_PATH="$dir${CMAKE_PREFIX_PATH:+:$CMAKE_PREFIX_PATH}"
    export LIBRARY_PATH="$dir/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
done
pkg-config --print-errors --exists libvvdec libvvenc uvg266 openjph 'libavcodec >= 61' \
    'libde265 = 1.1.3' 'x265 = 4.1' 'aom >= 3.12' SvtAv1Enc rav1e kvazaar
if [[ $1 == fixtures ]]; then
    bash benchmarks/sequence/configure-decoders.sh "$src" "$b" \
        -DENABLE_EXPERIMENTAL_FEATURES=ON -DCMAKE_EXPORT_COMPILE_COMMANDS=ON -DCMAKE_CXX_FLAGS_RELEASE="-O1 -DNDEBUG -ffp-contract=off" \
        -DWITH_X264=ON -DWITH_OpenH264_DECODER=ON -DWITH_JPEG_DECODER=ON \
        -DWITH_OpenJPEG_DECODER=ON -DWITH_OpenJPEG_ENCODER=ON -DWITH_OPENJPH_ENCODER=ON \
        -DWITH_VVDEC=ON -DWITH_VVENC=ON -DWITH_UVG266=ON \
        -DWITH_RAV1E=ON -DWITH_KVAZAAR=ON -DWITH_SvtEnc=ON
    bash benchmarks/sequence/capture-codec-tests.sh
    bash benchmarks/sequence/capture-uncompressed.sh --prepare
    python3 tools/compatibility/openjph_reference.py "$b" "$w/extra"
    reference() {
        c++ -O2 -std=c++17 -I"$b" -I"$src/libheif/api" -I"$src/include" \
            "benchmarks/sequence/${1}_reference.cc" -L"$2" -Wl,--disable-new-dtags,-rpath,"$2" \
            -lheif -o "$3"
    }
    for kind in j2k vvc av1_parameters; do
        reference "$kind" "$b/libheif" "$w/$kind-reference"
    done
    reference j2k "$w/extra" "$w/extra/j2k-reference"
    python3 tools/compatibility/openjph_reference.py "$b" "$w/scalar" scalar
    reference vvc "$w/scalar" "$w/scalar/vvc-reference"
elif [[ $1 == test ]]; then
    export LIBHEIF_TESTS=$src/tests HEIF_CORPUS=$src/examples
    export P1110_FIXTURES=$w/fixtures UNC_FIXTURES=$w/fixtures
    export J2K_REFERENCE=$w/j2k-reference J2K_EXTENDED_REFERENCE=$w/extra/j2k-reference
    export VVC_SCALAR_REFERENCE=$w/scalar/vvc-reference
    export VVC_REFERENCE=$w/vvc-reference AV1_PARAMETERS_REFERENCE=$w/av1_parameters-reference
    export AV1_REFERENCE_LIB=$b/libheif HEIC_WASM=$PWD/target/webcodecs/heif_webcodecs.wasm
    cargo fetch --locked
    bash benchmarks/sequence/build-webcodecs.sh
    if [[ -x "$deps/preview/deps/bin/vvdecapp" ]]; then
        export VVC_PREVIEW="$deps/preview" VVC_VECTOR_DIR="$PWD/target/conditional/p224/vectors"
        mkdir -p "$VVC_VECTOR_DIR"
    fi
    CONDITIONAL_FETCH=1 bash tools/compatibility/conditional.sh
    if [[ -n ${VVC_PREVIEW:-} ]]; then
        python3 tools/compatibility/vvc_dispatch.py
        python3 tools/compatibility/vvc_neon.py check
        VVC_EXPECT_VERSION=3.4.0-dev \
            LD_LIBRARY_PATH="$VVC_PREVIEW/deps/lib:$LD_LIBRARY_PATH" \
            VVC_PLANE_COMPARISON="$VVC_VECTOR_DIR/../vvc-preview.csv" \
            cargo test --offline --locked -p heif-vvc --all-features --test parameters -- \
                upstream_p1111_vvc_parameters --ignored
        cmp "$VVC_VECTOR_DIR/../vvc-preview.csv" docs/p219/vvc-planes-aarch64.csv
    fi
    cargo build --locked -p heif-capi
    P24_VVC_ROOT="$b/libheif" LIBHEIF_RUST="$PWD/target/debug/libheif.so" \
        P24_REPORT=target/conditional/p24 bash benchmarks/c-api/p24/vvc.sh
    P24_REPORT=target/conditional/p24 bash benchmarks/c-api/p24/optional.sh
    bash benchmarks/sequence/p216/run.sh target/conditional/p216
    P223_REPORT=target/conditional/p223 bash benchmarks/sequence/p223/run.sh --fetch
    P233_REPORT=target/conditional/p233 bash benchmarks/sequence/p233/run.sh --fetch
else
    exit 2
fi
