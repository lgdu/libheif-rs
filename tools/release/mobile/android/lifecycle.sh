#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# A dedicated device with the test APK and public debug fixtures installed.
# Do not erase device logs, replace another app or inspect user content.
set -euo pipefail
serial=${1:?pass one dedicated test device serial or emulator-5580}
adb_target() {
    adb -s "$serial" "$@"
}
package=io.github.lgdu.heif.example
component=$package/.MainActivity
launch=(-n "$component" -a android.intent.action.MAIN -c android.intent.category.LAUNCHER)
# Each activity gets a fresh ID, so an earlier session can never pass.
nonce=$(python3 -c 'import uuid;print(uuid.uuid4().hex)')
await_marker() {
    local text=$1
    for ((i=0;i<120;i++)); do
        if adb_target logcat -d -s HeifExample:I | grep -F "$nonce $text"; then return 0; fi
        sleep 1
    done
    echo "No $text marker" >&2
    return 1
}
checks=(--ez verify true --es run "$nonce")
if [[ ${2:-} == --restart ]]; then
    [[ $serial == emulator-5580 ]]
    [[ $(adb_target shell getprop ro.boot.qemu) == 1 || $(adb_target shell getprop ro.kernel.qemu) == 1 ]]
    checks+=(--ez verifyRecreation true)
fi
adb_target shell am start -S -W "${launch[@]}" "${checks[@]}"
if [[ ${2:-} == --restart ]]; then
    await_marker "Recreating activity after fixture checks"
    await_marker "Reused completed fixture checks"
fi
await_marker "Kotlin, JNI and both Prefab providers passed"
await_marker "Grid ready for background"
adb_target shell input keyevent KEYCODE_HOME
await_marker "Background cancelled request"
adb_target shell am start -W --activity-reorder-to-front "${launch[@]}"
await_marker "Resumed grid displayed"
echo 'Android activity cancellation and foreground recovery passed'

# Exercise reconstruction from Activity state only in our disposable AVD.
if [[ ${2:-} == --restart ]]; then
    old=$(adb_target shell pidof "$package")
    [[ $old =~ ^[0-9]+$ ]]
    adb_target shell input keyevent KEYCODE_HOME
    await_marker "Saved grid source"
    # UI_HIDDEN can also arrive from the OS independently of the trim command.
    if ! adb_target logcat -d -s HeifExample:I | grep -F "$nonce Background preview released"; then
        adb_target shell am send-trim-memory "$package" COMPLETE
        await_marker "Background preview released"
    fi
    # Keep the task and its saved instance state. No force-stop or data reset.
    for ((i=0;i<15;i++)); do
        adb_target shell am kill "$package"
        if ! adb_target shell pidof "$package" >/dev/null; then break; fi
        sleep 1
    done
    if adb_target shell pidof "$package" >/dev/null; then exit 1; fi
    adb_target shell am start -W --activity-reorder-to-front "${launch[@]}"
    await_marker "New process restored grid request"
    new=$(adb_target shell pidof "$package")
    [[ $new =~ ^[0-9]+$ && $new != "$old" ]]
    await_marker "Restored grid displayed 8064x6048 100fa22a39ccee22"
    records=$(adb_target logcat -d -s HeifExample:I)
    for event in "Recreating activity after fixture checks" "Reused completed fixture checks" \
            "Kotlin, JNI and both Prefab providers passed" "Grid ready for background"; do
        if [[ $(grep -Fc "$nonce $event" <<< "$records") != 1 ]]; then
            echo "Missing or duplicated activity event: $event" >&2
            exit 1
        fi
    done
    echo 'Android background trim and cold restart passed'
fi
