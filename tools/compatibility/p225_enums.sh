#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Match rustdoc JSON and compiler diagnostics to a pinned toolchain. All
# ordinary clients and libraries compile with stable Rust.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ $(rustdoc --version) == "rustdoc 1.85.0 "* ]] || {
    echo "Use Rust 1.85.0 for the rustdoc JSON schema" >&2
    exit 2
}
out=${1:-target/p225}
mkdir -p "$out"
work=$(mktemp -d "$(cd "$out" && pwd)/interface.XXXXXXXX")
echo "Working directory $work"
build() (
    local dir="$work/$1"
    mkdir -p "$dir"
    if [[ -n ${2:-} ]]; then
        git archive "$2" Cargo.toml Cargo.lock crates README.md | tar xf - -C "$dir"
        cd "$dir"
    fi
    options=(--locked --offline --workspace --lib --all-features --target-dir "$dir/target")
    RUSTC_BOOTSTRAP=1 RUSTDOCFLAGS="-Z unstable-options --output-format json" \
        cargo doc --no-deps "${options[@]}"
    cargo check "${options[@]}" --message-format json > "$dir/metadata.jsonl"
)
export CARGO_INCREMENTAL=0
build base 01c85ceff4198390a5a6677d9bde9c36bb3ab548
build p214 76bd9fb6b72b242aa4b2a60ca8cf3447ee5cf15d
build p22 e9676a7402ca02a13e3101344b4d35996e4219c4
build p23 f129f4aaa186dd9a392897c452ac16679987111d
build p24 af08c1bc66abec3081b9e13d38e18ea8042cc210
build candidate
python3 tools/compatibility/p225_enums.py "$work" "$out/enums.csv"
python3 tools/compatibility/p235_records.py "$work" "$out/records.csv"
