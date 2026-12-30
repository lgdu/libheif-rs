#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
test "$(uname -s)" = Darwin
work=target/apps/colorsync
mkdir -p "$work"
cc -std=c11 -Wall -Wextra -Werror -framework CoreGraphics -framework CoreFoundation \
    benchmarks/c-api/p223_colorsync.c -o "$work/colorsync"
cargo build --locked --manifest-path benchmarks/heic-hdr/src/Cargo.toml --bin icc-device \
    --target-dir "$work/cargo"
cp "$work/cargo/debug/icc-device" "$work/device"
python3 benchmarks/c-api/p223_colorsync.py "$work"
python3 benchmarks/c-api/p233_white.py --worker "$work/device" --colorsync "$work/colorsync" \
    --cache "$work/icc" --output target/apps/p233-white.csv
