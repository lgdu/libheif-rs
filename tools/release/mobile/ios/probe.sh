#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# An ad hoc test bundle only. No provisioning, permanent identity or upload.
set -euo pipefail
form=${1:?static or dynamic}
dest=$2
fixture=$3
framework=$4
[[ $form == static || $form == dynamic ]] || exit 2
app=$dest/Probe.app
id="${HEIF_PROBE_ID:-io.github.lgdu.heif.probe}.$form"
[[ $id =~ ^[a-zA-Z0-9-]+(\.[a-zA-Z0-9-]+)+$ ]] || exit 2
mkdir "$app"
cp "$dest/lifecycle" "$app/Probe"
cp "$fixture" "$app/large.heic"
if [[ $form == dynamic ]]; then
    mkdir -p "$app/Frameworks"
    cp -R "$framework" "$app/Frameworks/"
    codesign --force --timestamp=none --sign - "$app/Frameworks/libheif.framework"
fi
cat > "$app/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Probe</string>
<key>CFBundleIdentifier</key><string>$id</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleName</key><string>HeifProbe</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>MinimumOSVersion</key><string>14.0</string>
<key>LSRequiresIPhoneOS</key><true/>
<key>UIDeviceFamily</key><array><integer>1</integer></array>
<key>UILaunchScreen</key><dict/>
</dict></plist>
EOF
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict --deep "$app"
plutil -lint "$app/Info.plist"
