#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build only after build-perf.sh. The two diagnostic builds never replace
# the binaries used for RGB8 / peak RSS acceptance.
set -euo pipefail
cd "$(dirname "$0")/../.."
p13=7cdefee1071654bf7db9c9ca3e81dc5323ccdd28
source_repo=${1:-$PWD}
work=${2:-$PWD/target/heic-public}
work=$(realpath "$work")
native="$work/stack/native"
export PKG_CONFIG_PATH="$native/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
export LIBRARY_PATH="$native/lib:${LIBRARY_PATH:-}" LD_LIBRARY_PATH="$native/lib"
[[ ! -x "$work/stack/pkgconf/bin/pkg-config" ]] || export PATH="$work/stack/pkgconf/bin:$PATH"
pkg-config --exact-version=1.0.0 dav1d
old=$(mktemp -d "$work/p13.XXXXXXXX")
git -C "$source_repo" archive "$p13" crates Cargo.toml Cargo.lock benchmarks/heic-public | tar -x -C "$old"
# Backport just the clock entry point, re-export and separate CLI.
cp crates/heif-avif/src/stages.rs "$old/crates/heif-avif/src/"
sed -i 's/{Stages, profile_hdr}/{Stages, profile_hdr, profile_rgb8, profile_rgb8_threads}/' "$old/crates/heif-avif/src/lib.rs"
cp benchmarks/heic-public/{avif_stages.rs,Cargo.toml} "$old/benchmarks/heic-public/"
mkdir -p "$work/bin"
for version in p13 current; do
    tree=$PWD
    if [[ $version == p13 ]]; then tree=$old; fi
    cargo build --manifest-path "$tree/benchmarks/heic-public/Cargo.toml" --release --offline \
        --locked --target-dir "$work/profile-$version" --features profile-avif --bin avif-stages
    cp "$work/profile-$version/release/avif-stages" "$work/bin/avif-$version"
done
