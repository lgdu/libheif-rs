#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Compare the unpacked binary to a separate upstream installation.
set -euo pipefail
cd "$(dirname "$0")/../.."
export LC_ALL=C
archive=${1:?path to the built Linux SDK}
original=$(realpath "${DE265_PREFIX:-target/c-api/de265}")
tree="$PWD/target/libheif-bench/libheif-1.23.7"
work=$(mktemp -d "$PWD/target/check-sdk.XXXXXXXX")
mkdir "$work/moved sdk"
tar -xzf "$archive" -C "$work/moved sdk"
sdk="$work/moved sdk/$(basename "$archive" .tar.gz)"
library="$sdk/lib/libheif.so.1"
test "$(cat "$sdk/COMMIT")" = "${HEIF_REVISION:-$(git rev-parse HEAD)}"
bash "$sdk/verify-sdk.sh"
bash tools/release/check-encoders.sh "$sdk" "$work/encoders"
python3 benchmarks/c-api/p201_linkage.py --prefix "$sdk" --source "$tree" --sharp --archive-plugin-data
cmake -S examples/cmake -B "$work/cmake clients" -DCMAKE_BUILD_TYPE=Release \
    -DHEIF_SDK="$sdk" -DHEIC_SAMPLE="$tree/examples/example.heic" \
    -DAVIF_SAMPLE="$tree/tests/data/clap_cropped_irot_imir.avif"
cmake --build "$work/cmake clients" --parallel 2
ctest --test-dir "$work/cmake clients" --output-on-failure -V
if LD_LIBRARY_PATH="$original/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
    ctest --test-dir "$work/cmake clients" -R compare-HEIC -V >"$work/override.log" 2>&1; then
    echo 'CMake clients missed the HEVC decoder override' >&2
    exit 1
fi
grep -Fq 'libde265.so.0' "$work/override.log"
PYTHONPATH=benchmarks/c-api:benchmarks/heic-public python3 - "$sdk" <<'PY'
import platform
import re
import sys
from pathlib import Path
from p14_candidates import inspect_elf, require, digest
from perf import SDK_SHA256, SDK_VERSION
sdk = Path(sys.argv[1])
decoder = (sdk/'libde265-rs/lib/libde265.so.0').read_bytes()
require(digest(decoder) == SDK_SHA256[platform.machine()], f'wrong decoder {SDK_VERSION}')
linked = set(re.findall(r'\[([^]]+)\]', (sdk/'NEEDED').read_text()))
require('libde265.so.0' in linked and 'libheif.so.1' not in linked, 'wrong dependencies')
print('Stable libheif symbols:', inspect_elf((sdk/'lib/libheif.so.1').read_bytes(), linked))
PY
# Test the override in a fresh process. Both providers have the same SONAME.
if LD_LIBRARY_PATH="$original/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
    bash "$sdk/verify-sdk.sh" > "$work/shadow.log" 2>&1; then
    echo 'Decoder override went undetected' >&2
    exit 1
fi
grep -F "Unexpected HEIC decoder: $original/lib/libde265.so.0." "$work/shadow.log"
# Reuse the authenticated public fixture, avoiding another download.
cp target/heic-public/data/heic-rs/tests/fixtures/checker-1024.heic "$work/"
bash benchmarks/c-api/p161_native.sh "$tree" "$sdk/include" "$library" "$work"
bash benchmarks/c-api/p171_native.sh "$tree" "$sdk/include" "$library" "$work"
python3 benchmarks/c-api/rs_decoder_compare.py --sdk "$sdk" --de265 "$original" --work "$work/public" \
    --synthetic --static
links="$PWD/target/sdk-linkage-$(uname -m)"
mkdir -p "$links"
cp "$work/public"/{sdk-linkage,rust,c-read,c-heic-wide,c-sequences-public,c-sequences,c-static-sequences}.csv "$links/"
if [[ ${PROFILE_SDK_CLIENT:-false} == true || ${PROFILE_SDK_IMAGES:-false} == true ]]; then
    export C_API_WORK="$work/client" P20_SDK="$sdk" DE265_PREFIX="$original"
    bash benchmarks/c-api/native.sh rgb8
    bash benchmarks/c-api/native.sh profile
    out="$PWD/target/sdk-client-$(uname -m)"
    mkdir "$out"
    cp "$C_API_WORK"/c-{rgb8,full-trials}.csv "$C_API_WORK"/dynamic/{builds.json,c-*.csv} "$out/"
    python3 benchmarks/c-api/p20_dynamic_report.py --check-sdk "$out" \
        --revision "$(cat "$sdk/COMMIT")"
    if [[ ${PROFILE_SDK_IMAGES:-false} == true ]]; then
        # Keep the original binary, codec environment and SDK. Use separate
        # outputs so the small P13 controls can never enter the P20 totals.
        out="$PWD/target/sdk-images-$(uname -m)"
        export PKG_CONFIG_PATH="$original/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
        export LD_LIBRARY_PATH="$original/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
        export LIBRARY_PATH="$original/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
        mkdir "$work/images"
        cp "$C_API_WORK"/{rgb8,rss} "$work/images/"
        python3 benchmarks/c-api/p20_sdk_images.py --work "$work/images" --sdk "$sdk" \
            --data "$work/inputs" --output "$out" --download
        python3 benchmarks/c-api/p20_dynamic_report.py --check-sdk "$out" --images \
            --revision "$(cat "$sdk/COMMIT")"
    fi
fi
if [[ ${PROFILE_SDK_C11:-false} == true ]]; then
    # The C and C++ comparisons are independent. Never mix their timings,
    # process peaks, or client binaries in a single panel.
    export PKG_CONFIG_PATH="$original/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
    export LD_LIBRARY_PATH="$original/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    export LIBRARY_PATH="$original/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
    for panel in small images; do
        out="$PWD/target/sdk-c11-$(uname -m)/$panel"
        inputs=()
        report=()
        if [[ $panel == small ]]; then inputs=(--small); else report=(--images); fi
        python3 benchmarks/c-api/p20_sdk_images.py --plain-c "${inputs[@]}" \
            --work "$work/c11-$panel" --sdk "$sdk" --data "$work/inputs" --output "$out" --download
        python3 benchmarks/c-api/p20_dynamic_report.py --check-sdk "$out" --plain-c \
            "${report[@]}" --revision "$(cat "$sdk/COMMIT")"
    done
fi
