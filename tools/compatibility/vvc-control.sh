#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Diagnostic only. Vary dispatch in a disposable source tree after a failed
# comparison. Never count these runs as results for the original binaries.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="$(mktemp -d "$PWD/target/vvc-control.XXXXXXXX")"
cp -R Cargo.lock Cargo.toml crates "$work/"
bridge=crates/heif-vvc/bridge.cc
cp "$bridge" "$work/stock.cc"
cd "$work"
grep -m1 '^Features' /proc/cpuinfo
for arch in auto scalar neon; do
  for ffmpeg in auto scalar; do
    cp stock.cc "$bridge"
    mode=${arch^^}
    if [[ $arch == auto ]]; then mode=DEFAULT; fi
    sed -i "/params.threads = threads;/a\\      params.simd = VVDEC_SIMD_$mode;" "$bridge"
    if [[ $ffmpeg == scalar ]]; then
      sed -i '/#include <libavcodec\/avcodec.h>/a#include <libavutil/cpu.h>
              /return avcodec_open2(ctx, codec, nullptr)/i\      av_force_cpu_flags(0);' "$bridge"
    fi
    echo "VVdeC=$arch FFmpeg=$ffmpeg"
    if ! cargo test --locked --offline -p heif-vvc --all-features --test codec -- --test-threads=1 \
        > "$arch-$ffmpeg.log" 2>&1; then
      tail -n 15 "$arch-$ffmpeg.log"
    else
      grep '^test result:' "$arch-$ffmpeg.log"
    fi
  done
done
