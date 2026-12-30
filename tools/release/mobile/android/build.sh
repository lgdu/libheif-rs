#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
source "$(dirname "$0")/../env.sh"
bash "$here/prepare.sh"
python3 "$here/notices.py" "$work"
for target in aarch64-linux-android x86_64-linux-android; do
    bash "$here/codecs.sh" "$target"
    bash "$here/rust.sh" "$target"
    bash "$here/link.sh" "$target"
done
mkdir -p "$work/classes"
javac --release 8 -classpath "$ANDROID_HOME/platforms/android-35/android.jar" \
    -d "$work/classes" "$here/android/Heif.java"
jar cf "$work/classes.jar" -C "$work/classes" .
python3 "$here/android/package.py" "$work"
(cd "$out"; sha256sum *.aar | tee SHA256SUMS-android)
