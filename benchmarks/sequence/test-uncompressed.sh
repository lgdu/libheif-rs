#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after build-uncompressed.sh (Linux, GNU ld, pinned upstream Catch2).
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath "${UNCOMPRESSED_WORK:-target/uncompressed}")
export LIBHEIF_TESTS="$PWD/target/libheif-bench/libheif-1.23.7/tests"
export UNC_FIXTURES="$work/fixtures"
bash benchmarks/sequence/capture-uncompressed.sh
python3 benchmarks/sequence/uncompressed_audit.py --work "$work" --check
python3 benchmarks/sequence/uncompressed.py --work "$work" --check
# Keep fixture-bound assertions separate from offline unit tests.
packages=(-p heif-core -p heif-pixels -p heif-avif -p heif-heic)
features=heif-core/compression,heif-avif/encode,heif-heic/encode
cargo test --locked "${packages[@]}" --features "$features" --tests -- --ignored upstream_unc
cargo test --locked -p heif-core --features compression --lib --test uncompressed \
  --test uncompressed_box --test uncompressed_pixels --test pixel_data_types --test component_descriptions
