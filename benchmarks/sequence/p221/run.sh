#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after native.sh reference and clients. Use --fetch for public media.
set -euo pipefail
cd "$(dirname "$0")/../../.."
src="$PWD/benchmarks/sequence/p221"
source benchmarks/c-api/p22_env.sh
rustc --edition=2024 "${args[@]}" "$src/real.rs" -o "$run/real"
cc -std=c11 -Wall -Wextra -Werror -O2 -I"$prefix/include" "$src/reference.c" \
    -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" -lheif -o "$run/ref"
python3 "$src/compare.py" --run "$run" --reference "$prefix/lib" --rust "$run/rust" \
    --media "${P221_MEDIA:-$work/p221-media}" --report "$work/p22" "$@"
