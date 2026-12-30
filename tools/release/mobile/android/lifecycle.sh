#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# A dedicated device with the test APK and public debug fixtures installed.
# Do not erase device logs, replace another app or inspect user content.
set -euo pipefail
serial=${1:?pass one dedicated test device serial or emulator-5580}
adb_target() {
    adb -s "$serial" "$@"
}
component=io.github.lgdu.heif.example/.MainActivity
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
adb_target shell am start -S -W -n "$component" --ez verify true --es run "$nonce"
await_marker "Kotlin, JNI and both Prefab providers passed"
await_marker "Grid ready for background"
adb_target shell input keyevent KEYCODE_HOME
await_marker "Background cancelled request"
adb_target shell am start -W --activity-reorder-to-front -n "$component"
await_marker "Resumed grid displayed"
echo 'Android activity cancellation and foreground recovery passed'
