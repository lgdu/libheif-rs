#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Uses the P11 reference builds (or the combined conditional oracle).
set -euo pipefail
cd "$(dirname "$0")/../../.."
src=$PWD/benchmarks/sequence/p216
out=$(realpath -m "${1:-target/p216}")
source benchmarks/sequence/p216/build.sh
(cd "$work" && python3 "$src/compare.py" "$out/codecs.csv")
