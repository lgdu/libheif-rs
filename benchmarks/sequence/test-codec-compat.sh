#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Linux, after build-j2k.sh and build-avc.sh. No third-party samples in git.
set -euo pipefail
cd "$(dirname "$0")/../.."
bash benchmarks/sequence/capture-codec-tests.sh
work=$(realpath "${CODEC_TEST_WORK:-target/codec-tests}")
export P1110_FIXTURES="$work/fixtures" P1110_OUTPUT="$work/rust-j2k"
export LIBHEIF_TESTS="$PWD/target/libheif-bench/libheif-1.23.7/tests"
packages=(-p heif-core -p heif-j2k -p heif-avc -p heif-jpeg -p heif-heic -p heif-avif)
features=heif-j2k/openjph,heif-j2k/ffmpeg,heif-avc/ffmpeg,heif-jpeg/ffmpeg,heif-heic/ffmpeg,heif-avif/ffmpeg,heif-avif/libaom-decoder
cargo test --locked "${packages[@]}" --features "$features" --test codec --test inband_size \
    --test jpeg2000_upstream --test upstream -- --ignored upstream_p1110
cargo test --locked -p heif-core --lib --test avc --test jpeg2000 --test jpeg2000_upstream
cargo test --locked -p heif-j2k --features openjph,ffmpeg --test upstream
python3 benchmarks/sequence/codec_tests.py --work "$work" \
    --reference "${J2K_WORK:-target/j2k}/j2k-reference" --check
