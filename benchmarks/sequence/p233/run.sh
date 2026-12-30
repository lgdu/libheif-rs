#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use --fetch for external test inputs. Keep all reconstructed pictures local.
set -euo pipefail
cd "$(dirname "$0")/../.."/..
src=$PWD/benchmarks/sequence/p233
out=$(realpath -m "${P233_REPORT:-target/p233}")
input=$(realpath -m "${P233_MEDIA:-$out/public-ink}")
source benchmarks/sequence/p216/build.sh
cc -Wall -Wextra -Werror -std=c11 "$src/openjpeg.c" $(pkg-config --libs --cflags libopenjp2) -o "$work/openjpeg"
(cd "$work" && python3 "$src/palette.py" "$out" && python3 "$src/measure.py" "$input" "$out" "$@")
