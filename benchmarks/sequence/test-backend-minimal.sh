#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Exercise the public Rust API without the optional codec features.
# Run separately from --all-features to avoid Cargo feature unification.
set -euo pipefail
cd "$(dirname "$0")/../.."
cargo test --locked --no-default-features -p heif-avif -p heif-heic \
  --features heif-avif/encode,heif-heic/encode --lib --test alt_encoders --test kvazaar \
  -- explicit_backend_selection_never_falls_back explicit_selection_never_falls_back
cargo test --locked --no-default-features -p heif-avc -p heif-vvc -p heif-jpeg -p heif-j2k \
  --test codec -- decoder_selection_is_explicit reject_unavailable_encoder_and_invalid_options \
  explicit_unavailable_backend_never_changes_selection rgb_and_limits
