#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Native Linux release checks. Keep all inputs and intermediates out of the reports.
set -euo pipefail
cd "$(dirname "$0")/../.."
export LC_ALL=C
[[ $(uname -s) == Linux && $(uname -m) =~ ^(x86_64|aarch64)$ ]]
work=$(realpath -m "${C_API_WORK:-target/c-api}")
export C_API_WORK="$work"
mkdir -p "$work"
prefix="$PWD/target/libheif-bench/install"
src="$PWD/target/libheif-bench/libheif-1.23.7"
rust="$work/rust/libheif.so.1"
original="$prefix/lib/libheif.so.1"
jobs=${JOBS:-4}
case "${1:-}" in
  reference)
    # The distro 1.0.15 decoder changes two second-loop HEVC pictures.
    archive=libde265-1.1.3.tar.gz
    (
      cd "$work"
      if [[ ! -f $archive ]]; then
        curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 \
          "https://github.com/strukturag/libde265/releases/download/v1.1.3/$archive" -o "$archive"
      fi
      echo "554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905  $archive" | sha256sum -c -
      tar -xzf "$archive"
      cmake -S libde265-1.1.3 -B de265-build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON \
        -DCMAKE_INSTALL_PREFIX="$work/de265" -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_INSTALL_INCLUDEDIR=include \
        -DENABLE_SIMD=ON -DENABLE_DECODER=OFF -DENABLE_ENCODER=OFF -DENABLE_SDL=OFF
      cmake --build de265-build --parallel "$jobs"
      cmake --install de265-build
    )
    ;;
  clients|candidate|optional|stream|public|review|rgb8|profile|package|p20) ;;
  *) echo "Usage: bash $0 {reference|clients|candidate|optional|stream|public|review|rgb8|profile|package|p20}" >&2; exit 2 ;;
esac
de="${DE265_PREFIX:-$work/de265}"
export PKG_CONFIG_PATH="$de/lib/pkgconfig:${PKG_CONFIG_PATH:-}" CMAKE_PREFIX_PATH="$de:${CMAKE_PREFIX_PATH:-}"
export LD_LIBRARY_PATH="$de/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" LIBRARY_PATH="$de/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
pkg-config --exact-version=1.1.3 libde265
extra="${LIBHEIF_EXTRA:-$work/extra/libheif/libheif.so.1}"
client_args=()
if [[ -n "${P20_SDK:-}" && ( $1 == rgb8 || $1 == profile ) ]]; then
  sdk=$(realpath "$P20_SDK")
  client_args=(--sdk "$sdk")
  rust="$sdk/lib/libheif.so.1"
fi
case "$1" in
  candidate)
    # Static clients require the link-time path to the isolated libde265.
    bash benchmarks/c-api/candidate.sh
    ;;
  p20)
    bash benchmarks/c-api/p201_sharp.sh
    ;;
  reference)
    # Match Rust's separate multiply and add in exact-pixel comparisons.
    # rgb8 also measures the effect of native fused operations independently.
    HEIF_SEPARATE_ROUNDING=1 bash benchmarks/libheif/build.sh
    ;;
  clients)
    export LIBHEIF_TESTS="$src/tests"
    cargo test --locked -p heif-capi --features header-compression --lib -- --include-ignored | tee "$work/capi.txt"
    [[ $(grep -Ec '^test (layout::.*|.*::(c_layout|public_parameter_layout)) \.\.\. ok$' "$work/capi.txt") -ge 12 ]]
    grep -F '0 failed; 0 ignored;' "$work/capi.txt"
    bash benchmarks/c-api/check.sh
    for lib in "$original" "$rust"; do
      ldd "$lib" | grep -F "libde265.so.0 => $de/lib/"
    done
    bash bindings/go/check.sh
    bash bindings/node/check.sh
    python3 benchmarks/c-api/p217_bindings.py --work "$work" --prefix "$prefix"
    ;;
  optional)
    if [[ -z ${LIBHEIF_EXTRA:-} ]]; then
      cmake -S "$src" -B "$work/extra" -DCMAKE_CXX_FLAGS=-ffp-contract=off -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON \
        -DENABLE_PLUGIN_LOADING=ON -DWITH_UNCOMPRESSED_CODEC=ON -DWITH_EXAMPLES=OFF \
        -DBUILD_TESTING=OFF -DWITH_GDK_PIXBUF=OFF -DWITH_LIBSHARPYUV=OFF \
        -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF \
        -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF -DWITH_JPEG_DECODER=OFF -DWITH_JPEG_ENCODER=OFF \
        -DWITH_AOM_ENCODER=ON -DWITH_AOM_ENCODER_PLUGIN=OFF -DWITH_AOM_DECODER=OFF \
        -DWITH_X265=ON -DWITH_X265_PLUGIN=OFF
      cmake --build "$work/extra" --target heif --parallel "$jobs"
    fi
    if [[ ${P25_ORDERED:-0} == 1 ]]; then (source benchmarks/c-api/p25/ordered.sh); fi
    LIBHEIF_EXTRA="$extra" bash benchmarks/c-api/plugins.sh
    LIBHEIF_EXTRA="$extra" bash benchmarks/c-api/discovery.sh
    mkdir -p "$work/p219" "$work/registries" "$work/p23"
    bash benchmarks/c-api/p235/reload.sh "$prefix/include" "$extra" 1 "$work/p23" upstream
    for discovery in 0 1; do
      provider=$rust
      if [[ $discovery == 1 ]]; then provider=$work/discovery/libheif.so.1; fi
      bash benchmarks/c-api/p203_plugins.sh "$prefix/include" "$provider" "$discovery" "$work/registries"
      cp "$work/registries/p235-reload-rust-$discovery.csv" "$work/p23/"
    done
    {
      echo 'discovery,rounds,workers,init,cleanup,sessions'
      cat "$work/registries/plugins-"{0,1}.csv
    } >"$work/p219/plugin_cycles.csv"
    for suite in contract tracks plugins limits; do
      LIBHEIF_PREFIX="$prefix" LIBHEIF_EXTRA="$extra" bash "benchmarks/c-api/p134_$suite.sh"
    done
    python3 benchmarks/c-api/p134.py --work "$work"
    python3 benchmarks/c-api/extended.py --work "$work" --original "$original" --rust "$rust" --extra "$extra" --check
    ;;
  stream)
    bash benchmarks/sequence/p141/stream.sh
    bash benchmarks/sequence/p215/run.sh
    ;;
  review)
    LIBHEIF_EXTRA="$extra" LIBHEIF_RUST="$rust" bash benchmarks/c-api/p139_plugin.sh
    python3 benchmarks/c-api/p1310.py --prefix "$prefix" --extra "$extra" --rust "$rust" --output "$work/p13-boundaries.csv"
    for suite in alpha nal; do
      python3 "benchmarks/c-api/p141d_$suite.py" --prefix "$prefix" --original "$original" --rust "$rust" --output "$work/p141d-$suite.csv"
    done
    LIBHEIF_EXTRA="$extra" bash benchmarks/c-api/p235/unc.sh
    for suite in plugin encoder sensor camera; do
      provider="$extra"
      if [[ $suite == plugin || $suite == encoder ]]; then provider="$original"; fi
      python3 "benchmarks/c-api/p141b_$suite.py" --prefix "$prefix" --original "$provider" --rust "$rust" --output "$work/p141b-$suite.csv"
    done
    python3 benchmarks/c-api/p135.py --work "$work" --prefix "$prefix" --extra "$extra" --rust "$rust"
    python3 benchmarks/c-api/p13_final.py --work "$work" --prefix "$prefix" --extra "$extra" --rust "$rust"
    python3 benchmarks/c-api/upstream_cases.py --work "$work" --prefix "$prefix" --extra "$extra" --rust "$rust"
    ;;
  package)
    LIBHEIF_EXTRA="$extra" bash benchmarks/c-api/package.sh
    python3 benchmarks/c-api/p141b_modules.py --prefix "$prefix" --original "$extra" --rust "$rust" \
      --modules "$work/packages/release/lib/libheif" --output "$work/p141b-modules.csv"
    python3 benchmarks/c-api/p141d_modules.py --prefix "$prefix" --original "$original" --rust "$rust" \
      --modules "$work/packages/release/lib/libheif" --output "$work/p141d-modules.csv"
    LIBHEIF_EXTRA="$extra" bash benchmarks/c-api/p139.sh
    ;;
  rgb8)
    "${CXX:-c++}" -std=c++17 -O2 -Wall -Wextra -Werror -I"$prefix/include" \
        benchmarks/heic-public/reference.cc -L"$prefix/lib" -lheif -o "$work/rgb8"
    "${CC:-cc}" -O2 -Wall -Wextra -Werror benchmarks/heic-iso/src/rss.c -o "$work/rss"
    python3 benchmarks/c-api/release_rgb.py --work "$work" --original "$original" --rust "$rust" "${client_args[@]}"
    ;;
  profile)
    python3 benchmarks/c-api/p20_dynamic.py --full "$work/c-rgb8.csv" --rust "$rust" --output "$work/dynamic" "${client_args[@]}"
    ;;
  public)
    if [[ ${DOWNLOAD_PUBLIC:-0} == 1 ]]; then
      PYTHONPATH=benchmarks/heic-public python3 -c 'import corpus; corpus.prepare(corpus.manifest(), corpus.WORK/"data", True)'
      PYTHONPATH=benchmarks/avif-gain python3 -c 'from official import samples; from pathlib import Path; print(len(list(samples(Path("target/avif-iso/official"), True))))'
    fi
    python3 benchmarks/c-api/compare.py --work "$work" --original "$original" --rust "$rust" --check
    python3 benchmarks/c-api/extended.py --work "$work" --original "$original" --rust "$rust" --extra "$extra" --public --check
    python3 benchmarks/sequence/p141/covers.py --work "$work" --original "$original" --rust "$rust"
    python3 benchmarks/c-api/encode.py --work "$work" --prefix "$prefix" --rust "$rust" --public --check
    ;;
esac
