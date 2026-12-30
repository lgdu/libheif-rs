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
bash "$here/android/native.sh" "$ANDROID_SERIAL"
large="$work/app/src/debug/assets/large.heic"
adb install -t "$work/test.apk"
if [[ -s $large ]]; then
    bash "$here/android/lifecycle.sh" "$ANDROID_SERIAL" --restart
    if [[ ${MOBILE_TEST_V020:-0} == 1 ]]; then
        # The AVD and both test applications are local to this workflow.
        adb install -r -t "$work/legacy.apk"
        bash "$here/android/lifecycle.sh" "$ANDROID_SERIAL" --restart
        echo 'Kotlin consumer with published v0.2.0 passed'
    fi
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
