#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Match the binary SDK used for native Linux packages in tools/release/linux-sdk.sh.
set -euo pipefail
dir=$1
arch=$(uname -m)
case "$arch" in
    aarch64) sha=69666f6a7d2c6d02f7402ff9358735930c6e44edf814d47d02d12f0d1ca59007 ;;
    x86_64)  sha=dcfaee946db0e0bc428300e990da009edb6b81cccef76c3a73b21a01ccfd5233 ;;
    *) exit 2 ;;
esac
file="libde265-rs-0.1.2-linux-$arch-gnu-sdk.tar.gz"
mkdir "$dir"
cd "$dir"
curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 \
    "https://github.com/lgdu/libde265-rs/releases/download/v0.1.2/$file" -o "$file"
echo "$sha  $file" | sha256sum --check -
tar -xzf "$file" --strip-components=1
sha256sum --quiet -c SHA256SUMS
