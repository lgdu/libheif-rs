#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run from a clean Actions checkout on the target host.
set -euo pipefail
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 RUSTUP_TOOLCHAIN=stable
rustup toolchain install stable --profile minimal --target wasm32-unknown-unknown
rustc -vV
cargo test --locked -p heif-core -p heif-pixels -p heif-webcodecs --all-features
cargo build --locked -p heif-webcodecs --target wasm32-unknown-unknown --release
mkdir dist
cp target/wasm32-unknown-unknown/release/heif_webcodecs.wasm crates/heif-webcodecs/webcodecs.mjs LICENSE COPYING dist/
# Cargo runs the bridge test in crates/heif-webcodecs. Use a native
# absolute path so its Node subprocess can open the staged file too.
export HEIC_WASM="$GITHUB_WORKSPACE/dist/heif_webcodecs.wasm"
test -s dist/heif_webcodecs.wasm
cargo test --locked -p heif-webcodecs -- --ignored wasm_bridge
# Run the Node suite against the staged JS, without packaging the tests.
cp crates/heif-webcodecs/webcodecs.test.mjs dist/
node --test dist/webcodecs.test.mjs
git rev-parse HEAD >dist/COMMIT
cd dist
hash=(sha256sum)
if ! command -v sha256sum >/dev/null; then hash=(shasum -a 256); fi
"${hash[@]}" COPYING LICENSE COMMIT webcodecs.mjs heif_webcodecs.wasm > SHA256SUMS
"${hash[@]}" -c SHA256SUMS
