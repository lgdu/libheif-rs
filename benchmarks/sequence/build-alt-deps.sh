#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Pinned Debian trixie binaries for Linux x86-64. Extract locally without
# installing packages or replacing the system codecs used by FFmpeg.
set -euo pipefail
cd "$(dirname "$0")/../.."
if [[ $(uname -sm) != "Linux x86_64" ]]; then
  echo "On other platforms, install rav1e and SvtAv1Enc and run build-kvazaar.sh." >&2
  exit 2
fi
export ALT_WORK="${ALT_WORK:-$PWD/target/alt-encoders}"
mkdir -p "$ALT_WORK/deps"
extract_deb() {
  local path=$1 hash=$2
  local file="${path##*/}"
  if [[ ! -f "$file" ]]; then
    curl -fsSL --retry 3 "https://deb.debian.org/debian/pool/main/$path" -o "$file.tmp"
    mv "$file.tmp" "$file"
  fi
  echo "$hash  $file" | sha256sum -c -
  dpkg-deb -x "$file" deps
}
(
  cd "$ALT_WORK"
  extract_deb r/rust-rav1e/librav1e0.7_0.7.1-9+b2_amd64.deb \
    d5b1373a8d6905ee4523faf1db7a626dc660e03836ec91b616e57ba386f47eb6
  extract_deb r/rust-rav1e/librav1e-dev_0.7.1-9+b2_amd64.deb \
    86a6cfdc8f4dd750cf042fa39426e5df8ae5fb51bd2b86450da3418b0fd62cc5
  extract_deb s/svt-av1/libsvtav1enc2_2.3.0+dfsg-1_amd64.deb \
    cdaf961c3cc4fe78a19ff18c17d83d813f78a378fdcc4c86ccbb9b54e84ae599
  extract_deb s/svt-av1/libsvtav1enc-dev_2.3.0+dfsg-1_amd64.deb \
    13a94fcea44146a19e7f579b72346cb01afc149cdbd94113b70318f34eb61c6f
  sed -i 's|^prefix=/usr$|prefix=${pcfiledir}/../../..|' \
    deps/usr/lib/x86_64-linux-gnu/pkgconfig/{rav1e,SvtAv1Enc}.pc
)
bash benchmarks/sequence/build-kvazaar.sh
