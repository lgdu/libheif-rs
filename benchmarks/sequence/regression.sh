#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Full offline replay with prebuilt comparison workers and locally verified inputs.
set -euo pipefail
cd "$(dirname "$0")/../.."
if [[ $# != 1 ]]; then
    echo "Usage: $0 NEW_OUTPUT_DIRECTORY (see docs/p10-regression.zh-CN.md)" >&2
    exit 2
fi
root=$PWD
# The published transparent HDR table includes architecture and CPU count.
python3 -c 'import os, platform, sys
if platform.machine() != "x86_64" or not {0, 1, 3, 4} <= os.sched_getaffinity(0):
    sys.exit("Full replay requires Linux x86-64 with CPUs 0, 1, 3 and 4 available for transparent.py")'
output=$(realpath -m -- "$1")
avif="${AVIF_DATA:-$root/target/avif-iso/official}"
heic="${HEIC_DATA:-$root/target/heic-public/data}"
seek="${HEIC_SEEK_DATA:-$heic}"
media="${PLAYER_DATA:-$root/target/sequence-players/data}"
avif_work="${GAIN_WORK:-$root/target/avif-iso}"
archive="${AVIF_ARCHIVE:-$root/target/avif-iso/third/libavif.tar.gz}"
work="${SEQUENCE_WORK:-$root/target/sequence-interop}"
components="${COMPONENT_WORK:-$root/target/annotation-components/bin}"
preview="${PREVIEW:-$root/target/release/examples/alpha_playback}"
catch="${SEQUENCE_TESTS:-$root/target/sequence-upstream}"
for binary in "$work"/{rust,reference} "$components"/{rust,reference} "$preview" \
    "$avif_work"/bin/{official-rust,official-original,decode-rust,decode-original,encode-rust,encode-original,rss} \
    target/heic-public/bin/{rust,reference}; do
    [[ -x $binary ]] || { echo "Missing comparison worker: $binary" >&2; exit 1; }
done
for input in "$avif" "$heic" "$media" "$seek" "$archive" "$heic/heic.fyi/depth-map.heic"; do
    [[ -e $input ]] || { echo "Missing input: $input" >&2; exit 1; }
done

# Never read stale reports after a failed worker or overwrite a checked-in CSV.
mkdir -- "$output"
mkdir "$output/bin"
ln -s "$(realpath "$work/rust")" "$output/bin/rust"
ln -s "$(realpath "$work/reference")" "$output/bin/reference"
export OPENBLAS_NUM_THREADS=1
h=benchmarks/heic-public
a=benchmarks/avif-gain
s=benchmarks/sequence

python3 "$h/replay.py" --data "$heic" --output "$output/heic-public.csv" --check
python3 "$h/sequence.py" --data "$heic" --output "$output/heic-sequence.csv" --check
python3 "$h/seek.py" --data "$seek" --output "$output/heic-seek.csv" --check
python3 "$h/seek_aux.py" --output "$output/heic-seek-aux.csv" --check
python3 "$h/reorder.py" --data "$seek" --output "$output/heic-reorder.csv" --check
python3 "$a/official.py" --work "$avif_work" --data "$avif" --output "$output/avif-official.csv" \
    --wide-alpha-output "$output/avif-alpha-precision.csv" --check
python3 "$a/transparent.py" --work "$avif_work" --data "$avif" --output "$output/transparent-final" --verify-only
python3 "$a/sequence.py" --work "$avif_work" --data "$avif" --archive "$archive" --output "$output/tracks" --check

run_sequence() {
    local suite=$1
    shift
    echo "Running $suite"
    python3 "$s/$suite.py" --work "$output/bin" --check "$@"
}
run_sequence interop --trace-hevc
run_sequence public --avif-data "$avif" --heic-data "$heic"
run_sequence composition
run_sequence composition --sweep
run_sequence public --avif-data "$avif" --heic-data "$heic" --with-cover
run_sequence open_gop --heic-data "$heic" --limits
run_sequence auxiliary
run_sequence timeline
run_sequence tracks
run_sequence dynamic
run_sequence dynamic_public --avif-data "$avif" --heic-data "$seek"
run_sequence album --avif-data "$avif" --heic-data "$heic"
run_sequence regions
run_sequence annotations --components "$components"
run_sequence players --data "$media"
run_sequence legacy --data "$media" --avif-data "$avif" --archive "$archive"
run_sequence export --data "$media"
run_sequence export_alpha --data "$media"
run_sequence joint --data "$avif" --preview "$preview"
run_sequence preview_public --data "$media" --preview "$preview"
run_sequence audio --preview "$preview"
run_sequence vfr_rgb --encoder "$avif_work/bin/official-original"
run_sequence remux --heic "$seek" --avif "$avif"
run_sequence calibration
run_sequence updates --extra "$components"
run_sequence updates_public --avif-data "$avif" --heic-data "$heic"
run_sequence profiles
P10_EXTENDED=1 SEQUENCE_TESTS="$catch" bash "$s/upstream.sh"
python3 "$s/upstream.py" --work "$catch" --check
python3 "$s/upstream.py" --work "$catch" --additional --check
cp "$catch"/sequence-upstream{,-additional}.csv "$output/bin/"
python3 "$s/regression.py" --results "$output" --check
