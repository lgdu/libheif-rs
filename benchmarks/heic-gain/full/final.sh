#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd -P)
: "${T01:?Path to the three-channel source}" "${P17:?Path to the Display P3 phone source}"
: "${GAIN_WORK:?Folder containing bin/decode-original and bin/decode-rust}" "${SDK:?Rust libde265.so folder}"
: "${LD_LIBRARY_PATH:?Upstream decoder and HEIC libraries}"
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
export PYTHONDONTWRITEBYTECODE=1
build="$GAIN_WORK/full-quality-target"
cargo build --offline --locked --manifest-path "$here/Cargo.toml" --release -j1 --target-dir "$build"
python3 "$here/quality.py" --p17 "$P17" --t01 "$T01" --sdk "$SDK" \
    --bin "$GAIN_WORK/bin" --transcode "$build/release/transcode"
