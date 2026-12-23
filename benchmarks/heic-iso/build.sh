#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")"
export UPSTREAM=${UPSTREAM:-"$PWD/../de265-compare/upstream"}
export PKG_CONFIG_PATH="$UPSTREAM/de265-install/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
test "$(pkg-config --modversion libde265)" = 1.1.3
mkdir -p bin
cc -std=c11 -O2 -Wall -Wextra src/rss.c -o bin/rss
features=()
if [[ ${OPPO:-0} == 1 ]]; then
    test "$(pkg-config --modversion libturbojpeg)" = 2.1.5
    export LIBRARY_PATH="$(pkg-config --variable=libdir libturbojpeg):${LIBRARY_PATH:-}"
    features=(--features oppo)
fi
cargo build "${features[@]}" --manifest-path src/Cargo.toml --target-dir cargo --release --locked --offline
install -m700 cargo/release/rust bin/rust
sha256sum bin/rust bin/rss
bash build-ref.sh
