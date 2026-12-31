#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use --fetch for external test inputs. Keep all reconstructed pictures local.
set -euo pipefail
cd "$(dirname "$0")/../.."/..
src=$PWD/benchmarks/sequence/p233
out=$(realpath -m "${P233_REPORT:-target/p233}")
input=$(realpath -m "${P233_MEDIA:-$out/public-ink}")
avc=$(realpath -m "${P233_FIELDS:-$out/public-fields}")
source benchmarks/sequence/p216/build.sh
cc -std=c11 -Wall -Wextra -Werror -O2 -I"$AVC_WORK/oracle" -I"$ref/libheif/api" -I"$ref/include" \
    "$src/../p221/reference.c" -L"$AVC_WORK/oracle/libheif" \
    -Wl,-rpath-link,"$AVC_WORK/oracle/libheif${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" -lheif -o "$work/reference"
cc -Wall -Wextra -Werror -std=c11 "$src/openjpeg.c" $(pkg-config --libs --cflags libopenjp2) -o "$work/openjpeg"
c++ -std=c++17 -Wall -Wextra -Werror -O2 "$src/levels.cc" $(pkg-config --cflags --libs openjph) -o "$work/levels"
(cd "$work" && python3 "$src/levels.py" "$out")
(cd "$work" && python3 "$src/fields.py" "$avc" "$out" --switches "$(dirname "$out")/p24" "$@")
(cd "$work" && python3 "$src/palette.py" "$out" && python3 "$src/measure.py" "$input" "$out" "$@")
(cd "$work" && python3 "$src/coverage.py" "$input" "$out" "$@")
