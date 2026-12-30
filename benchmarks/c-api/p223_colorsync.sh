#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
test "$(uname -s)" = Darwin
work=target/apps/colorsync
mkdir -p "$work"
cc -std=c11 -Wall -Wextra -Werror -framework CoreGraphics -framework CoreFoundation \
    benchmarks/c-api/p223_colorsync.c -o "$work/colorsync"
cargo build --locked -p heif-heic --lib
lib=$(pwd)/target/debug
rustc --edition=2024 -D warnings -L "dependency=$lib/deps" -L "native=$(pkg-config --variable=libdir libde265)" \
    --extern "heif_heic=$lib/libheif_heic.rlib" benchmarks/c-api/p218_device.rs -o "$work/device"
python3 benchmarks/c-api/p223_colorsync.py "$work"
