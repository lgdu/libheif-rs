#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
source "$(dirname "$0")/../env.sh"
bash "$here/prepare.sh"
python3 "$here/notices.py" "$work"
for target in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios; do
    bash "$here/codecs.sh" "$target"
    bash "$here/rust.sh" "$target"
    bash "$here/link.sh" "$target"
done
bash "$here/ios/package.sh"
bash "$here/ios/verify.sh"
(cd "$out"; shasum -a 256 *.zip | tee SHA256SUMS-ios)
