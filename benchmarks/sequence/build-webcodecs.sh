#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
work=${WEB_WORK:-target/webcodecs}
cargo build --release --locked --target wasm32-unknown-unknown -p heif-webcodecs --target-dir "$work/cargo"
install -m644 "$work/cargo/wasm32-unknown-unknown/release/heif_webcodecs.wasm" "$work/"
install -m644 crates/heif-webcodecs/webcodecs.mjs "$work/"
