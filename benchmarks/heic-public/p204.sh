#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use clean checkouts. Keep the timed Rust workers separate from instrumentation.
set -euo pipefail
cd "$(dirname "$0")/../.."
previous=$(realpath "${1:?checkout of the P20.3 reference}")
work=$(realpath "${2:?empty working directory}")
root=$PWD
base=$root/target/heic-public
[[ $(git -C "$previous" rev-parse HEAD) == 2ffd7bd254170891ae62cdb0e3b2344f2e2a5cb9 ]]
git diff --quiet HEAD -- crates benchmarks/heic-public
git -C "$previous" diff --quiet HEAD -- crates benchmarks/heic-public
export CARGO_BUILD_JOBS=${JOBS:-2} CARGO_INCREMENTAL=0 PYTHONDONTWRITEBYTECODE=1
export CMAKE_GENERATOR="Unix Makefiles"
unset LD_PRELOAD LD_AUDIT CARGO_BUILD_TARGET RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
manifest=benchmarks/heic-public/Cargo.toml
cargo fetch --locked --manifest-path "$manifest"
cargo fetch --locked --manifest-path "$previous/$manifest"
cargo fetch --locked
if ! P13_AVIF=1 bash benchmarks/heic-public/build-perf.sh > "$work/build.log" 2>&1; then
    tail -40 "$work/build.log"
    exit 1
fi
native=$base/stack/native
export PKG_CONFIG_PATH="$native/lib/pkgconfig" LD_LIBRARY_PATH="$native/lib" LIBRARY_PATH="$native/lib"
if [[ -x "$base/stack/pkgconf/bin/pkg-config" ]]; then export PATH="$base/stack/pkgconf/bin:$PATH"; fi
pkg-config --exact-version=1.0.0 dav1d
pkg-config --exact-version=1.23.7 libheif
python3 benchmarks/heic-public/avif_meter.py "$native" "$base/stack/heif-build" "$base" "$work/meter"
cargo build --manifest-path "$previous/$manifest" --target-dir "$work/previous" \
    --release --locked --offline --features avif --bin avif-rgb
cp "$work/previous/release/avif-rgb" "$base/bin/p203"
cargo build --manifest-path "$previous/$manifest" --target-dir "$work/previous" \
    --release --locked --offline --features profile-avif --bin avif-stages
cp "$work/previous/release/avif-stages" "$base/bin/p203-stages"
cargo build --target-dir "$work/instrumented" -p heif-avif \
    --release --locked --offline --features bench --example avif-output
cp "$work/instrumented/release/examples/avif-output" "$base/bin/"
python3 -u benchmarks/heic-public/p204_avif.py --data "$work/inputs" --download --meter "$work/meter" \
    --output "$work/avif-$(uname -m).json"
