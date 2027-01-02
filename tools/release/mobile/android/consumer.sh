#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build the example strictly from the packaged AAR, including both Prefab modules.
source "$(dirname "$0")/../env.sh"
cd "$work"
cp -R "$here/android/example" app
mkdir -p app/libs app/src/debug/assets
cp "$out/$sdk-android.aar" app/libs/
cp "$upstream/examples/example.heic" app/src/debug/assets/test.heic
cp "$upstream/tests/data/clap_cropped_irot_imir.avif" app/src/debug/assets/test.avif
cp "$upstream/tests/data/with-alpha-512x512.heic" app/src/debug/assets/alpha.heic
prepare_large_grid "$work/app/src/debug/assets/large.heic"
gradle=gradle-8.11.1
curl -q -fsSL --retry 3 --proto '=https' --proto-redir '=https' \
    "https://services.gradle.org/distributions/$gradle-bin.zip" -o gradle.zip
echo "f397b287023acdba1e9f6fc5ea72d22dd63669d59ed4a289a29b1a76eee151c6  gradle.zip" | sha256sum -c -
unzip -q gradle.zip
# Hosted runners share IP addresses. Use Google's Maven Central mirror as the
# first Central repository for the test project, retaining its standard fallback.
cat > "$work/mirror.gradle" <<'EOF'
beforeSettings { s ->
    s.pluginManagement.repositories {
        google()
        maven { url 'https://maven-central.storage-download.googleapis.com/maven2/' }
    }
    s.dependencyResolutionManagement.repositories {
        google()
        maven { url 'https://maven-central.storage-download.googleapis.com/maven2/' }
    }
}
EOF
"$work/$gradle/bin/gradle" -p "$work/app" -I "$work/mirror.gradle" --no-daemon --max-workers "$jobs" assembleDebug
apks=(app/build/outputs/apk/debug/*.apk)
[[ ${#apks[@]} == 1 && -s ${apks[0]} ]]
cp "${apks[0]}" test.apk
"$ANDROID_HOME/build-tools/35.0.0/zipalign" -c -P 16 4 test.apk
unzip -Z1 test.apk > apk-contents
for abi in arm64-v8a x86_64; do
    for so in libheif libheif_jni libheif_example libheif_static_example; do
        grep -Fx "lib/$abi/$so.so" apk-contents
    done
done

# A user following the README can pair this source tree with the original
# v0.2.0 AAR. Build a second app against that exact binary in candidate CI.
if [[ ${MOBILE_TEST_V020:-0} == 1 ]]; then
    cp -R "$here/android/example" "$work/legacy"
    mkdir -p "$work/legacy/libs" "$work/legacy/src/debug"
    cp -R "$work/app/src/debug/assets" "$work/legacy/src/debug/assets"
    aar=libheif-rs-0.2.0-android.aar
    dest="$work/legacy/libs/$aar"
    curl -q -fsSL --retry 3 --proto '=https' --proto-redir '=https' \
        "https://github.com/lgdu/libheif-rs/releases/download/v0.2.0/$aar" -o "$dest"
    echo "ae8a5c4c04f15b802355154e19acf72d76b67f16d529ebaa85bb1e10cb859919  $dest" | sha256sum -c -
    "$work/$gradle/bin/gradle" -p "$work/legacy" -I "$work/mirror.gradle" \
        --offline --no-daemon --max-workers "$jobs" assembleDebug
    apks=(legacy/build/outputs/apk/debug/*.apk)
    [[ ${#apks[@]} == 1 && -s ${apks[0]} ]]
    cp "${apks[0]}" "$work/legacy.apk"
fi
