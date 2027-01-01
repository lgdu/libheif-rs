#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Uses the uncompressed-codec build from native.sh optional.
set -euo pipefail
cd "$(dirname "$0")/../../.."
src=$PWD/benchmarks/c-api/p235
source benchmarks/c-api/p22_env.sh
export P235_WORK="$run" P235_REF="$prefix/lib" P235_REPORT="$work/p23"
export P235_UNC="$(dirname "${LIBHEIF_EXTRA:-$work/extra/libheif/libheif.so.1}")"
mkdir -p "$P235_REPORT"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
    "$src/sensor.c" -L"$P235_UNC" -Wl,-rpath-link,"$LD_LIBRARY_PATH" -lheif -ldl -o "$run/sensor"
rustc --edition=2024 "${args[@]}" "$src/sensor.rs" -o "$run/sensor-rs"
(cd "$run" && ./sensor-rs)
python3 "$src/sensor.py"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
    "$src/probe.c" -L"$P235_UNC" -Wl,-rpath-link,"$LD_LIBRARY_PATH" -lheif -ldl -o "$run/probe"
rustc --edition=2024 "${args[@]}" "$src/region.rs" -o "$run/region"
python3 "$src/region.py"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
    "$src/conflict.c" -L"$P235_UNC" -Wl,-rpath-link,"$LD_LIBRARY_PATH" -lheif -ldl -o "$run/conflict"
python3 "$src/conflict.py"
p24="$src/../p24"
export P24_REPORT="$work/p24" PYTHONPATH="$src:$p24${PYTHONPATH:+:$PYTHONPATH}"
mkdir -p "$P24_REPORT"
rustc --edition=2024 "${args[@]}" "$p24/packed.rs" -o "$run/packed"
python3 "$p24/packed.py"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
    "$p24/storage.c" -L"$P235_UNC" -Wl,-rpath-link,"$LD_LIBRARY_PATH" -lheif -ldl -o "$run/storage"
python3 "$p24/storage.py"
python3 "$p24/coordinates.py"
p25="$src/../p25"
export P25_REPORT="$work/p25"
mkdir -p "$P25_REPORT"
cc -std=c11 -O2 -Wall -Wextra -Werror -Wno-unused-function -I"$prefix/include" \
    "$p25/centers.c" -L"$P235_UNC" -Wl,-rpath-link,"$LD_LIBRARY_PATH:$prefix/lib" -lheif -ldl -o "$run/centers"
rustc --edition=2024 "${args[@]}" "$p25/centers.rs" -o "$run/centers-rs"
python3 "$p25/centers.py"
