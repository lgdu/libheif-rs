#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Replay the Linux all-feature Rust inventory, including ignored tests.
# The optional reference builds are external inputs, see docs/release.zh-CN.md.
set -euo pipefail
cd "$(dirname "$0")/../.."
case "$(uname -sm)" in
    "Linux x86_64") simd=avx2; flag=avx2 ;;
    "Linux aarch64") simd=neon; flag=asimd ;;
    *) echo "Unsupported conditional test host" >&2; exit 2 ;;
esac
grep -qw "$flag" /proc/cpuinfo || { echo "Missing $flag" >&2; exit 2; }
export CARGO_TERM_COLOR=never
for var in LIBHEIF_TESTS UNC_FIXTURES P1110_FIXTURES J2K_WORK AVC_WORK J2K_REFERENCE \
    J2K_EXTENDED_REFERENCE VVC_REFERENCE AV1_PARAMETERS_REFERENCE AV1_REFERENCE_LIB \
    HEIC_WASM EIGHT_BIT_LIBS; do
    [[ -n ${!var:-} ]] || { echo "Missing $var" >&2; exit 2; }
done
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
root=$(realpath -m "${CONDITIONAL_WORK:-target/conditional}")
mkdir -p "$root"
work=$(mktemp -d "$root/run.XXXXXXXX")
echo "Conditional logs: $work"
if [[ $simd == neon && -n ${VVC_SCALAR_REFERENCE:-} ]]; then
    export VVC_COMPARISON="$work/vvc-arm64.csv" VVC_PLANE_COMPARISON="$work/vvc-planes.csv"
fi
export P1110_OUTPUT="$work/images" HEIF_APPLE_FIXTURE_DIR="$work/apple" X264_TIMING_CSV="$work/x264-timing.csv" X264_PARAMETER_CSV="$work/x264.csv"
mkdir "$P1110_OUTPUT" "$HEIF_APPLE_FIXTURE_DIR"
export HEIF_CORPUS="${HEIF_CORPUS:-$PWD/target/avif-iso/official/av1-avif/testFiles/Link-U}"
base_libs="${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
all=(cargo test --workspace --all-features --locked --offline)
run() {
    local group=$1
    shift
    echo "Running $group"
    "$@" > "$work/$group.log" 2> "$work/$group.err" || {
        tail -n 24 "$work/$group.err" >&2
        tail -n 32 "$work/$group.log" >&2
        return 1
    }
}
LD_LIBRARY_PATH="$prefix/lib$base_libs" run workspace "${all[@]}" --no-fail-fast || incomplete=yes
LD_LIBRARY_PATH="$prefix/lib$base_libs" run pinned "${all[@]}" -- --ignored libheif
LD_LIBRARY_PATH="$prefix/lib$base_libs" run fixtures "${all[@]}" -- --ignored upstream_unc upstream_p1110 local_file_types context::upstream:: mini::upstream::
run parameters "${all[@]}" -- --ignored upstream_p1111 export_apple_fixtures wasm_bridge --test-threads=1
cmp docs/p24/p24-x264.csv "$X264_PARAMETER_CSV"
cmp docs/p24/p24-x264-timing.csv "$X264_TIMING_CSV"
LD_LIBRARY_PATH="$AV1_REFERENCE_LIB$base_libs" run av1 cargo test --locked --offline -p heif-avif \
    --all-features --test parameters -- --ignored upstream_av1_parameter_encodes
# x265_api_get may dlopen the *unversioned* multilib as a fallback.
# Keep that lookup in the isolated 8-bit directory even when the host
# has a development symlink pointing at a high-depth system build.
IFS=: read -ra codec_dirs <<< "$EIGHT_BIT_LIBS"
for dir in "${codec_dirs[@]}"; do
    if [[ -f $dir/libx265.so.215 && ! -e $dir/libx265.so ]]; then
        mkdir "$work/eight"
        ln -s "$(realpath "$dir/libx265.so.215")" "$work/eight/libx265.so"
        EIGHT_BIT_LIBS="$work/eight:$EIGHT_BIT_LIBS"
        break
    fi
done
for codec in heic avif; do
    LD_LIBRARY_PATH="$EIGHT_BIT_LIBS$base_libs" run "eight-$codec" cargo test --locked --offline \
        -p "heif-$codec" --all-features --test encode -- --ignored eight_bit_only_backend
done
run "$simd" cargo test --release -p heif-heic -p heif-avif --lib --features bench \
    --locked --offline -- --ignored matrix_stages
# Ignored tests introduced after P13 need actual files from two independent
# writers and a conversion.cc oracle, not the ordinary unit-test corpus.
modern="$work/p20"
build=${P201_ORACLE_BUILD:-$AV1_REFERENCE_LIB/..}
download=()
if [[ ${CONDITIONAL_FETCH:-0} == 1 ]]; then download=(--download); fi
python3 benchmarks/c-api/p219_conditional.py "$modern" --source "$LIBHEIF_TESTS/.." \
    --build "$build" "${download[@]}"
P201_DIR="$modern" HEIF_P20_GRID_OUTPUT="$modern/grid" HEIF_P20_LAYER_INPUT="$modern/layers" \
    HEIF_RS_DISABLED="${HEIF_RS_DISABLED:+$HEIF_RS_DISABLED,}sharpyuv" \
    run modern cargo test --locked --offline --all-features -p heif-avif -p heif-pixels \
    --lib --test color_state -- --ignored independent_writer p202_strict_transparent_tail_tiles \
    edges::compare_reference rounding::compare_order
python3 benchmarks/c-api/p219_conditional.py "$modern" --verify
[[ -z ${incomplete:-} ]] || { echo "Regular tests failed" >&2; exit 1; }
python3 tools/compatibility/conditional.py "$work" "$simd"
