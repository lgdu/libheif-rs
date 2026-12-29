#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Keep the P19 timing executables, then separately re-link their adapter objects.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath "${1:?empty working directory}")
base="$PWD/target/heic-public"
native="$base/stack/native"
git diff --quiet HEAD -- crates benchmarks/heic-public
export CARGO_BUILD_JOBS=${JOBS:-2} CARGO_INCREMENTAL=0 PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
export CMAKE_GENERATOR="Unix Makefiles"
unset LD_PRELOAD LD_AUDIT CARGO_BUILD_TARGET RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
PYTHONPATH=benchmarks/heic-public python3 - "$work" <<'PY'
from pathlib import Path
import sys
from types import SimpleNamespace
from p20_heic import extras, inputs
root = Path(sys.argv[1])
files = list(extras(root, download=True))
if len(list(inputs(SimpleNamespace(extra=files, data=root, download=True)))) != 10:
    raise ValueError("incomplete HEIC inputs")
PY
cargo fetch --locked --manifest-path benchmarks/heic-public/Cargo.toml
if ! P13_AVIF=1 bash benchmarks/heic-public/build-perf.sh >"$work/build.log" 2>&1; then
    tail -30 "$work/build.log"
    exit 1
fi
export PKG_CONFIG_PATH="$native/lib/pkgconfig" LD_LIBRARY_PATH="$native/lib" LIBRARY_PATH="$native/lib"
if [[ -x "$base/stack/pkgconf/bin/pkg-config" ]]; then export PATH="$base/stack/pkgconf/bin:$PATH"; fi
pkg-config --exact-version=1.1.3 libde265
pkg-config --exact-version=1.23.7 libheif
python3 benchmarks/heic-public/heic_meter.py "$native" "$base/stack/heif-build" "$base" "$work/meter"
python3 benchmarks/heic-public/perf.py --data "$work" \
  --extra "$work/P01.heic" "$work/P09.heic" "$work/pug.heic" "$work/image_large.heic" \
  --output "$work/score.json"
python3 benchmarks/heic-public/p20_heic.py --data "$work" --meter "$work/meter" \
  --score "$work/score.json" --output "$work/heic-$(uname -m).json"
