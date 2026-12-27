#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build an optional standalone still decoder. The normal demuxer has no HEVC dependency.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=${WEB_WORK:-target/webcodecs}
archive=${DE265_RS_SOURCE_ARCHIVE:?Supply the libde265-rs v0.1.2 release source archive}
echo "a41c473ed8d1bc76129a64f41fc9068251f5974214fe7a77a97cf99e0cc0bd4c  $archive" | sha256sum -c -
mkdir -p "$work"
build=$(mktemp -d "$work/decoder-XXXXXX")
trap 'rm -rf -- "$build"' EXIT
tar -xzf "$archive" -C "$build"
mkdir "$build/adapter"
cat >"$build/adapter/Cargo.toml" <<MANIFEST
[workspace]
[package]
name = "heif-software"
version = "0.1.0"
edition = "2024"
publish = false
[lib]
path = "$PWD/crates/heif-webcodecs/src/software.rs"
crate-type = ["cdylib"]
[dependencies]
heif-core = { path = "$PWD/crates/heif-core" }
heif-pixels = { path = "$PWD/crates/heif-pixels" }
de265-core = { path = "../libde265-rs-0.1.2/crates/de265-core" }
[profile.release]
overflow-checks = true
MANIFEST
cargo build --offline --manifest-path "$build/adapter/Cargo.toml" --release \
  --target wasm32-unknown-unknown --target-dir "$work/software-cargo"
install -m644 "$work/software-cargo/wasm32-unknown-unknown/release/heif_software.wasm" "$work/"
install -m644 crates/heif-webcodecs/webcodecs.mjs "$work/"
