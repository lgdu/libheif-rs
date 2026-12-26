#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux plugin oracle. Never substitute it for the P10 reference installation.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="${BACKEND_WORK:-$PWD/target/decoder-backends}"
mkdir -p "$work"
work=$(cd "$work" && pwd)
src="$PWD/target/libheif-bench/libheif-1.23.7"
test -f "$src/tests/sequence_vfr_durations.cc" || bash benchmarks/libheif/build.sh
b="$work/oracle"
bash benchmarks/sequence/configure-decoders.sh "$src" "$b"
cmake --build "$b" --parallel "${JOBS:-3}" --target sequence_vfr_durations
(
  cd "$b/tests"
  LD_LIBRARY_PATH="$b/libheif:${LD_LIBRARY_PATH:-}" \
    ./sequence_vfr_durations -r junit -o "$work/upstream.xml"
)
"${CXX:-c++}" -O2 -std=c++20 -Wall -Wextra -I"$src/tests" -I"$b" -I"$src/libheif" \
  -I"$src/libheif/api" -I"$src/include" benchmarks/sequence/backend_reference.cc \
  "$b/tests/libtestframework.a" -L"$b/libheif" -Wl,--disable-new-dtags,-rpath,"$b/libheif" \
  -lheif -pthread -o "$work/backend-reference"
cargo build --manifest-path benchmarks/sequence/Cargo.toml --target-dir "$work/cargo" \
  --release --locked --features backends --bin backend-worker
install -m755 "$work/cargo/release/backend-worker" "$work/"
