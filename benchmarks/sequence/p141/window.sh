#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run from the repository root after building the pinned reference.
set -euo pipefail
src="$PWD/benchmarks/sequence/p141"
work=$(realpath -m "${P141_WORK:-target/p141-window}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
input=$(realpath "${1:?Pass Shaka Sintel v-0144p-0100k-libx264.mp4}")
before=a9460624de63a164397535c64d2ec40ddf053ab6
labels=()
case "${2:-}" in
    "") ;;
    --p16)
        before=42705ca3dae8f90e3b9d28fd6fe41d47d0ff6a1a
        labels=(--p16)
        ;;
    --p18)
        before=41972823842ab1368ab9c5a68b15a0486103f1b1
        labels=(--p18)
        ;;
    --p17)
        before=cca9a34d0e4a9ac5bee4eef26cd1f5e467476311
        labels=(--p17)
        ;;
    *) echo "Expected a source file and optionally --p16, --p17 or --p18" >&2; exit 2 ;;
esac
mkdir -p "$work"
echo "f9e973f44570fffeb32651bd08c85a14377dca5013a95cb3d91929e7a3a25ae9  $input" | sha256sum -c -
old=$(mktemp -d "$work/base-XXXXXX")
git archive "$before" Cargo.toml Cargo.lock crates | tar -xf - -C "$old"
for version in old new; do
    manifest=Cargo.toml
    opts=(--cfg current)
    if [[ $version == old ]]; then
        manifest="$old/Cargo.toml"
        if [[ ${#labels[@]} == 0 ]]; then opts=(); fi
    fi
    cargo build --release --locked --manifest-path "$manifest" --target-dir "$work/$version" -p heif-core -p heif-sequence -p heif-capi
    lib="$work/$version/release"
    ln -sfn libheif.so "$lib/libheif.so.1"
    rustc --edition=2024 -O "${opts[@]}" --extern heif_core="$lib/libheif_core.rlib" \
        -L dependency="$lib/deps" "$src/window.rs" -o "$work/$version-probe"
done
rustc --edition=2024 -O --extern heif_core="$lib/libheif_core.rlib" \
    --extern heif_sequence="$lib/libheif_sequence.rlib" -L dependency="$lib/deps" \
    -L native="$(pkg-config --variable=libdir libde265)" -L native="$(pkg-config --variable=libdir dav1d)" \
    "$src/window_decode.rs" -o "$work/window-decode"
cc -O2 benchmarks/heic-iso/src/rss.c -o "$work/rss"
cc -std=c11 -O2 -Wall -I"$prefix/include" "$src/client.c" -L"$prefix/lib" \
    -Wl,-rpath-link,"$prefix/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" -lheif -o "$work/client"
cd "$work"
ffmpeg -nostdin -loglevel error -i "$input" -map 0:v:0 -an -vf scale=192:80,setsar=1 -pix_fmt yuv420p \
    -c:v libx265 -preset ultrafast -tag:v hvc1 -crf 29 \
    -x265-params pools=none:frame-threads=1:bframes=3:b-adapt=0:scenecut=0:keyint=48:min-keyint=48:log-level=error:open-gop=0 \
    -video_track_timescale 24000 -y b.mp4
./new-probe make b.mp4
python3 "$src/window.py" --work "$work" --original "$prefix/lib" --rust "$work/new/release" "${labels[@]}"
