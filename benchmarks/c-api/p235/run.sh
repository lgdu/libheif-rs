#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../../.."
src=$PWD/benchmarks/c-api/p235
source benchmarks/c-api/p22_env.sh
export P235_WORK="$run" P235_REF="$prefix/lib" P235_REPORT="$work/p23"
mkdir -p "$P235_REPORT"
bash "$src/clients.sh"
python3 "$src/shared_go.py"
rustc --edition=2024 "${args[@]}" "$src/make.rs" -o "$run/make"
(cd "$run" && ./make)
bash "$src/pools.sh"
python3 "$src/pools.py"
rustc --edition=2024 "${args[@]}" "$src/links.rs" -o "$run/links"
python3 "$src/links.py"
rustc --edition=2024 "${args[@]}" "$src/gops.rs" -o "$run/gops"
python3 "$src/gops.py"
rustc --edition=2024 "${args[@]}" "$src/reader.rs" -o "$run/reader"
python3 "$src/bounded.py"
python3 "$src/directory.py"
python3 "$src/edits.py"
python3 "$src/compact.py"
python3 "$src/masks.py"
python3 "$src/diagnostics.py"
cc -std=c11 -Wall -Wextra -Werror -O2 "$src/temporal.c" \
    $(pkg-config --cflags --libs aom dav1d) -o "$run/temporal"
rustc --edition=2024 "${args[@]}" "$src/temporal.rs" -o "$run/temporal-rs"
python3 "$src/temporal.py"
if [[ ${1:-} == --sdk ]]; then
    bash "$src/sdk.sh" "$run/sdk"
    export P235_DE265_RS="$run/sdk/lib"
fi
cc -std=c11 -Wall -Wextra -Werror -O2 "$src/reconstruct.c" \
    $(pkg-config --cflags --libs x265) -o "$run/reconstruct"
rustc --edition=2024 "${args[@]}" "$src/quality.rs" -o "$run/quality"
python3 "$src/quality.py"
cc -std=c11 -Wall -Wextra -Werror -Wno-unused-function -O2 -I"$prefix/include" \
    "$src/threads.c" -Wl,--export-dynamic -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" \
    -lheif -ldl $(pkg-config --cflags libde265 dav1d) -o "$run/threads"
rustc --edition=2024 "${args[@]}" "$src/precision.rs" -o "$run/precision"
python3 "$src/planes.py"
python3 "$src/surfaces.py"
rustc --edition=2024 "${args[@]}" "$src/sites.rs" -o "$run/sites"
python3 "$src/signals.py"
rustc --edition=2024 "${args[@]}" "$src/paths.rs" -o "$run/paths"
python3 "$src/geometry.py"
rustc --edition=2024 "${args[@]}" "$src/gamut.rs" -o "$run/gamut"
python3 "$src/gamut.py"
rustc --edition=2024 "${args[@]}" "$src/cascade.rs" -o "$run/cascade"
python3 "$src/cascade.py"
cc -std=c11 -Wall -Wextra -Werror -Wno-unused-function -O2 -I"$prefix/include" \
    "$src/interrupt.c" -Wl,--export-dynamic -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" \
    -lheif -ldl $(pkg-config --cflags libde265 dav1d) -o "$run/interrupt"
python3 "$src/interrupt.py"
rustc --edition=2024 "${args[@]}" "$src/blend.rs" -o "$run/blend"
python3 "$src/blend.py"
rustc --edition=2024 "${args[@]}" "$src/device.rs" -o "$run/device"
P218_PROFILES="${P218_PROFILES:-$work/device-profiles}" python3 "$src/device.py"
python3 "$src/gray.py"
rustc --edition=2024 "${args[@]}" "$src/camera.rs" -o "$run/camera-rs"
python3 "$src/camera.py"
source "$src/../p24/clients.sh" default
source "$src/../p25/clients.sh" default
