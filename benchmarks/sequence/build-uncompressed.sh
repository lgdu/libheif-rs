#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${UNCOMPRESSED_WORK:-$PWD/target/uncompressed}"
mkdir -p "$work"
work=$(cd "$work" && pwd)
src="$PWD/target/libheif-bench/libheif-1.23.7"
test -f "$src/tests/uncompressed_sequence_tiles.cc" || bash benchmarks/libheif/build.sh
b="$work/oracle"
bash benchmarks/sequence/configure-decoders.sh "$src" "$b" -DENABLE_EXPERIMENTAL_FEATURES=ON
mapfile -t suites < <(cmake --build "$b" --target help | sed -n 's/^\.\.\. \(uncompressed_[a-z0-9_]*\)$/\1/p')
suites+=(component_descriptions pixel_data_types)
cmake --build "$b" --parallel "${JOBS:-3}" --target "${suites[@]}"
mkdir -p "$work/results"
for name in "${suites[@]}"; do
  (cd "$b/tests" && LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" "./$name" -r junit -o "$work/results/$name.xml")
done
"${CXX:-c++}" -O2 -std=c++20 -Wall -Wextra -I"$src/tests" -I"$b" -I"$src/libheif" \
  -I"$src/libheif/api" -I"$src/include" benchmarks/sequence/uncompressed_reference.cc \
  "$b/tests/libtestframework.a" -L"$b/libheif" -Wl,--disable-new-dtags,-rpath,"$b/libheif" \
  -lheif -pthread -o "$work/uncompressed-reference"
target="${UNCOMPRESSED_TARGET_DIR:-$work/cargo}"
cargo build --locked --release --manifest-path benchmarks/sequence/Cargo.toml \
  --target-dir "$target" --bin uncompressed-worker
install -m755 "$target/release/uncompressed-worker" "$work/"
