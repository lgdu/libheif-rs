#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../../.."
src="$PWD/benchmarks/sequence"
source benchmarks/c-api/p22_env.sh
mkdir -p "$work/p23" "$run/gaps"
for program in p221/real p215/check p232/ranges p232/switch p232/physical; do
    rustc --edition=2024 "${args[@]}" "$src/$program.rs" -o "$run/${program#*/}"
done
cc -std=c11 -Wall -Wextra -Werror -O2 -I"$prefix/include" "$src/p221/reference.c" \
    -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" -lheif -o "$run/ref"
cc -std=c11 -Wall -Wextra -Werror -Wno-unused-function -O2 -I"$prefix/include" "$src/p232/raw.c" \
    -L"$prefix/lib" -Wl,-rpath-link,"$prefix/lib:$LD_LIBRARY_PATH" -lheif -ldl -o "$run/raw"
(cd "$run/gaps"; ../check)
(cd "$run"; ./ranges > "$work/p23/p232-ranges.csv"; cp paused.csv "$work/p23/p232-paused.csv")
python3 "$src/p232/probe.py" --run "$run" --reference "$prefix/lib" --rust "$run/rust" \
    --media "${P221_MEDIA:-$work/p221-media}" --report "$work/p23" "$@"
if [[ -n "${P24_COLD_SEEK:-}" ]]; then
    c++ -std=c++17 -Wall -Wextra -Werror -O2 "$src/p232/direct.cc" \
        $(pkg-config --cflags --libs libde265) -o "$run/direct"
    /usr/bin/python3 "$src/p232/cold_seek.py" --run "$run" \
        --source "${P221_MEDIA:-$work/p221-media}/switch.mov" --output "$P24_COLD_SEEK"
fi
if [[ -n "${WEB_WORK:-}" ]]; then
    python3 "$src/p232/web.py" --work "$WEB_WORK" --run "$run" --output "$work/p23/p232-web.csv" \
        ${CHROMIUM:+--chromium "$CHROMIUM"}
fi
