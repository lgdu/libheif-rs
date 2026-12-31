#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux. Use the same library search paths as the P11 codec builds.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath -m "${PARAMETER_WORK:-target/parameters}")
b=$(realpath "${J2K_WORK:-target/j2k}/oracle")
src="$PWD/target/libheif-bench/libheif-1.23.7"
bin=$(realpath -m "${PARAMETER_BIN:-$work/cargo}")
mkdir -p "$work"
export X264_TIMING_CSV="$work/x264-timing.csv" X264_PARAMETER_CSV="$work/x264-parameters.csv"
export J2K_REFERENCE="$work/j2k-parameters-reference"
export VVC_REFERENCE="${VVC_REFERENCE:-${VVC_WORK:-target/vvc}/vvc-reference}"
for target in parameters j2k; do
  output="$work/parameters-reference"
  link=()
  if [[ $target == j2k ]]; then
    output=$J2K_REFERENCE
    link=(-Wl,--disable-new-dtags,-rpath,"$b/libheif")
  fi
  "${CXX:-c++}" -std=c++17 -O2 -Wall -Wextra -I"$b" -I"$src/libheif/api" -I"$src/include" \
    "benchmarks/sequence/${target}_reference.cc" -L"$b/libheif" "${link[@]}" -lheif -o "$output"
done
cargo build --locked --target-dir "$bin" --manifest-path benchmarks/sequence/Cargo.toml \
  --features alt,vvc,avc,j2k,jpeg --bin parameter-worker
install -m755 "$bin/debug/parameter-worker" "$work/"
python3 benchmarks/sequence/backend_switches.py --work "$work" --check
python3 benchmarks/sequence/parameters.py --work "$work" --check
cargo test --locked -p heif-core --features compression --test unci_parameters
cargo test --locked -p heif-avc -p heif-j2k -p heif-vvc --all-features --test parameters \
  -- --include-ignored --test-threads=1
cmp docs/p24/p24-x264.csv "$X264_PARAMETER_CSV"
cmp docs/p24/p24-x264-timing.csv "$X264_TIMING_CSV"
bash benchmarks/sequence/test-av1-parameters.sh
if [[ -n ${OPENJPH_EXTENDED_LIB:-} ]]; then
  : "${J2K_EXTENDED_REFERENCE:?set J2K_EXTENDED_REFERENCE to the matching j2k-reference}"
  python3 benchmarks/sequence/parameters.py --work "$work" --openjph-extended --check
  cargo test --locked -p heif-j2k --all-features --test tile_parts -- --ignored
fi
