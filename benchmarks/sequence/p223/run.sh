#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use --fetch to populate the cache with public JPEG test inputs.
set -euo pipefail
cd "$(dirname "$0")/../../.."
src=$PWD/benchmarks/sequence/p223
out=$(realpath -m "${P223_REPORT:-target/p223}")
input=$(realpath -m "${P223_MEDIA:-$out/public-jpeg}")
source benchmarks/sequence/p216/build.sh
cc -std=c11 -Wall -Wextra -Werror -O2 "$src/ink.c" -ljpeg -o "$work/ink"
(cd "$work" && python3 "$src/compare.py" "$input" "$out/p223-codecs.csv" "$@")
