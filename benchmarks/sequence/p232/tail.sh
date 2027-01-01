#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../../.."
ulimit -c 0
src="$PWD/benchmarks/sequence/p232"
export LIBHEIF_RUST="${LIBHEIF_RUST:-$PWD/target/debug/libheif.so}"
mkdir -p "$(dirname "$LIBHEIF_RUST")"
source benchmarks/c-api/p22_env.sh
rs="${DE265_RS_PREFIX:-$PWD/target/de265-rs}"
out="$PWD/target/p24-player"
mkdir -p "$out"
read -r name bytes sha url < <(awk -F, '$1=="switch.mov"{print $1,$2,$3,$4}' "$src/../p221/inputs.csv")
if [[ -n "${P221_MEDIA:-}" ]]; then
    cp "$P221_MEDIA/$name" "$run/$name"
else
    curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 "$url" -o "$run/$name"
fi
test "$(stat -c %s "$run/$name")" = "$bytes"
echo "$sha  $run/$name" | sha256sum --check -
rustc --edition=2024 "${args[@]}" "$src/switch.rs" -o "$run/switch"
"$run/switch" "$run/$name" "$run"
c++ -std=c++17 -Wall -Wextra -Werror -O2 "$src/direct.cc" \
    $(pkg-config --cflags --libs libde265) -o "$run/direct"
/usr/bin/python3 "$src/tail_seek.py" --run "$run" --source "$run/$name" \
    --upstream "$de/lib/libde265.so.0" --rust "$rs/lib/libde265.so.0" --output "$out/tail.csv"
/usr/bin/python3 "$src/negotiation.py" --run "$run" --source "$run/$name" \
    --upstream "$de/lib/libde265.so.0" --rust "$rs/lib/libde265.so.0" --output "$out/negotiation.csv"
/usr/bin/python3 "$src/caps_control.py" --run "$run" --source "$run/$name" \
    --upstream "$de/lib/libde265.so.0" --rust "$rs/lib/libde265.so.0" --output "$out/caps-control.csv"
/usr/bin/python3 "$src/trace80.py" --run "$run" --source "$run/$name" \
    --upstream "$de/lib/libde265.so.0" --rust "$rs/lib/libde265.so.0" --output "$out/trace80.csv"
