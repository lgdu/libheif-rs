#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Use only a fresh SDK test AVD. Never install on a connected user's device.
source "$(dirname "$0")/../env.sh"
cd "$work"
export ANDROID_AVD_HOME=$work/avds
mkdir -p "$ANDROID_AVD_HOME"
test -c /dev/kvm && test -w /dev/kvm
export ANDROID_SERIAL=emulator-5580
test -z "$(adb devices | awk 'NR>1 && $1=="emulator-5580" {print $1}')"
echo no | "$ANDROID_HOME/cmdline-tools/latest/bin/avdmanager" create avd -n heif_test \
    --device pixel_6 --package 'system-images;android-35;google_apis;x86_64'
"$ANDROID_HOME/emulator/emulator" -avd heif_test -no-window -no-snapshot -noaudio -no-boot-anim \
    -accel on -no-metrics -gpu swiftshader_indirect -port 5580 > emulator.log 2>&1 &
pid=$!
cleanup() {
    if (( $? )); then
        tail -50 emulator.log
        timeout 15 adb logcat -d -s AndroidRuntime:E linker:E HeifExample:I || true
    fi
    if kill -0 "$pid" 2>/dev/null; then
        timeout 10 adb emu kill || kill "$pid" || true
    fi
}
trap cleanup EXIT
timeout 150 adb wait-for-device
timeout 240 bash -c 'until adb shell getprop sys.boot_completed | grep -q 1; do sleep 2; done'
adb shell getprop ro.build.version.release
adb shell getconf PAGE_SIZE
adb shell mkdir -p /data/local/tmp/heif
cd "$work/build/x86_64-linux-android"
adb push libheif.so {c,cpp,roundtrip,cancel}-{shared,static} "$work"/app/src/debug/assets/{test.heic,test.avif,alpha.heic} \
    /data/local/tmp/heif/
large="$work/app/src/debug/assets/large.heic"
if [[ -s $large ]]; then adb push "$large" /data/local/tmp/heif/large.heic; fi
adb shell 'cd /data/local/tmp/heif && chmod 755 c-* cpp-* roundtrip-* cancel-*'
for mode in shared static; do
    prefix='cd /data/local/tmp/heif && export LD_LIBRARY_PATH=$PWD &&'
    for client in c cpp; do
        adb shell "$prefix ./$client-$mode libde265 test.heic" | tr -d '\r' | grep -Fx 'libde265 1280x854 9563ad71245621e0'
        adb shell "$prefix ./$client-$mode dav1d test.avif" | tr -d '\r' | grep -Fx 'dav1d 64x64 9a67e30862ebb142'
        adb shell "$prefix ./$client-$mode libde265 alpha.heic" | tr -d '\r' | grep -Fx 'libde265 512x512 d89e046c853540e3'
    done
    if [[ -s $large ]]; then
        adb shell "$prefix ./cancel-$mode large.heic" | tr -d '\r' | \
            grep -Fx 'retry 8064x6048 100fa22a39ccee22 tiles=192 polls=192'
        adb shell "$prefix ./cpp-$mode libde265 large.heic" | tr -d '\r' | \
            grep -Fx 'libde265 8064x6048 100fa22a39ccee22'
    fi
    adb shell "$prefix ./roundtrip-$mode $mode.avif"
    adb pull "/data/local/tmp/heif/$mode.avif" "$work/$mode.avif"
done
cmp "$work/shared.avif" "$work/static.avif"
adb install -t "$work/test.apk"
if [[ -s $large ]]; then
    bash "$here/android/lifecycle.sh" "$ANDROID_SERIAL"
else
    adb shell am start -W -n io.github.lgdu.heif.example/.MainActivity --ez verify true
    for ((i=0;i<40;i++)); do
        adb logcat -d -s HeifExample:I > "$work/kotlin.log"
        if grep -F 'Kotlin, JNI and both Prefab providers passed' "$work/kotlin.log"; then
            echo 'Android emulator passed'
            exit 0
        fi
        sleep 1
    done
    exit 1
fi
