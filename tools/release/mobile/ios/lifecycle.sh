#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# The UIKit host is a temporary simulator test and never part of either SDK.
set -euo pipefail
udid=$1
form=$2
dest=$3
app=$dest/Probe.app
bash "$(dirname "$0")/probe.sh" "$form" "$dest" "$4" "$5"
id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Info.plist")
xcrun simctl install "$udid" "$app"
container=$(xcrun simctl get_app_container "$udid" "$id" data)
events="$container/Documents/events.txt"
# A unique bundle per form and a new simulator guarantee a fresh log.
test ! -s "$events"
await_event() {
    for ((i=0;i<90;i++)); do
        if [[ -s $events ]] && grep -Fx "$1" "$events"; then return 0; fi
        sleep 1
    done
    if [[ -s $events ]]; then cat "$events"; fi
    xcrun simctl spawn "$udid" log show --last 2m --predicate 'process == "Probe"' |tail -30
    return 1
}
xcrun simctl launch "$udid" "$id" --test-pressure
await_event ready
xcrun simctl launch "$udid" com.apple.Preferences
await_event background
xcrun simctl launch "$udid" "$id"
await_event 'resumed 8064x6048 100fa22a39ccee22'
await_event 'released preview'
echo "UIKit $form cancellation and foreground recovery passed"
xcrun simctl terminate "$udid" "$id"
xcrun simctl launch "$udid" "$id" --restore-grid
await_event 'restored 8064x6048 100fa22a39ccee22'
printf '%s\n' ready background cancelled 'native 192 100fa22a39ccee22' 'resumed 8064x6048 100fa22a39ccee22' \
    'released preview' 'cold start' 'restored 8064x6048 100fa22a39ccee22' |diff -u - "$events"
echo "UIKit $form injected warning and cold restart passed"
xcrun simctl uninstall "$udid" "$id"
