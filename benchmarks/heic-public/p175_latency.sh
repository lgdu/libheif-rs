#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after build-perf.sh and perf.py on a dedicated Linux worker.
set -euo pipefail
prior=$(realpath "${1:?provide a clean prior checkout}")
cd "$(dirname "$0")/../.."
root=$PWD
stack=$PWD/target/heic-public/stack
native=$stack/native
export PATH="$stack/pkgconf/bin:$PATH" PKG_CONFIG_PATH="$native/lib/pkgconfig"
export LD_LIBRARY_PATH="$native/lib" LIBRARY_PATH="$native/lib"
unset LD_PRELOAD LD_AUDIT CARGO_BUILD_TARGET
pkg-config --exact-version=1.1.3 libde265
dir=$(realpath "${WORK:?specify the public corpus directory}")/latency
mkdir "$dir"
cp target/heic-public/bin/rss "$dir/rss"
build() {
    local project=$1 version=$2 lib="$dir/build-$2/release/deps"
    git -C "$project" rev-parse HEAD >"$dir/$version.sha"
    cargo build --manifest-path "$project/benchmarks/heic-public/Cargo.toml" --bin heic-public \
        --release --locked --offline --target-dir "$dir/build-$version"
    local core=("$lib"/libheif_core-*.rlib) heic=("$lib"/libheif_heic-*.rlib)
    rustc --edition=2024 -O --extern heif_core="${core[0]}" --extern heif_heic="${heic[0]}" \
        -L dependency="$lib" -L native="$native/lib" benchmarks/heic-public/p175_latency.rs -o "$dir/$version"
    ldd "$dir/$version" | grep -F "libde265.so.0 => $native/lib/libde265.so.0 "
}
build "$prior" before
build "$root" after
cd "$dir"
fixture=../heic-rs/tests/fixtures/flat-64.heic
echo "832f19c74d689d7b9d235f5dfe6e81ed824d60900f0360d1953b413b736816ac  $fixture" | sha256sum -c -
./before create "$fixture" "${@:2}"
python3 "$root/benchmarks/heic-public/p175_latency.py" "${@:2}" >../latency.csv
if [[ ${2:-} == --p18 ]]; then
    python3 "$root/benchmarks/heic-public/p175_latency.py" --split >../split.csv
    cargo build --manifest-path "$root/benchmarks/heic-public/Cargo.toml" --bin heic-grid-stages \
        --features profile-heic --release --locked --offline --target-dir "$dir/instrumented"
    cp "$dir/instrumented/release/heic-grid-stages" grid
    ldd ./grid | grep -F "libde265.so.0 => $native/lib/libde265.so.0 "
    python3 "$root/benchmarks/heic-public/p185_grid.py" .. >../grid.csv
fi
