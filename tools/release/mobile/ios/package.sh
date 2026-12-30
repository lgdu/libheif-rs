#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
source "$(dirname "$0")/../env.sh"
base=$work/ios
device=$work/build/aarch64-apple-ios
arm=$work/build/aarch64-apple-ios-sim
intel=$work/build/x86_64-apple-ios
mkdir -p "$base"/{iphoneos,iphonesimulator,static,dynamic}
for file in libheif libheif.a; do
    cp "$device/$file" "$base/iphoneos/$file"
    xcrun lipo -create "$arm/$file" "$intel/$file" -output "$base/iphonesimulator/$file"
    xcrun lipo "$base/iphonesimulator/$file" -verify_arch arm64 x86_64
done
for platform in iphoneos iphonesimulator; do
    cur=$base/$platform
    display=iPhoneOS
    if [[ $platform == iphonesimulator ]]; then display=iPhoneSimulator; fi
    framework=$cur/libheif.framework
    mkdir -p "$framework/Modules"
    cp -R "$work/headers/libheif" "$framework/Headers"
    cp -R "$work/headers" "$cur/include"
    cp "$cur/libheif" "$framework/"
    echo 'framework module libheif { header "heif.h" export * }' > "$framework/Modules/module.modulemap"
    echo 'module libheif { header "libheif/heif.h" export * }' > "$cur/include/module.modulemap"
    cat > "$framework/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleDevelopmentRegion</key><string>en</string>
<key>CFBundleName</key><string>libheif</string>
<key>CFBundleExecutable</key><string>libheif</string>
<key>CFBundleIdentifier</key><string>io.github.lgdu.libheif</string>
<key>CFBundlePackageType</key><string>FMWK</string>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>1</string>
<key>MinimumOSVersion</key><string>$ios_min</string>
<key>CFBundleSupportedPlatforms</key><array><string>$display</string></array>
<key>DTPlatformName</key><string>$platform</string>
</dict></plist>
EOF
    plutil -lint "$framework/Info.plist"
    codesign --force --sign - --timestamp=none "$framework"
    codesign --verify --strict "$framework"
done
xcodebuild -create-xcframework \
    -framework "$base/iphoneos/libheif.framework" -framework "$base/iphonesimulator/libheif.framework" \
    -output "$base/dynamic/libheif.xcframework"
xcodebuild -create-xcframework \
    -library "$base/iphoneos/libheif.a" -headers "$base/iphoneos/include" \
    -library "$base/iphonesimulator/libheif.a" -headers "$base/iphonesimulator/include" \
    -output "$base/static/libheif.xcframework"
for form in dynamic static; do
    root=$base/$form/libheif.xcframework
    cp -R "$work/notices" "$root/Notices"
    cp "$work/COMMIT" "$root/"
    archive="$out/$sdk-ios-$form.xcframework.zip"
    (cd "$base/$form"; COPYFILE_DISABLE=1 zip -qrX "$archive" libheif.xcframework)
    swift package compute-checksum "$archive"
    unzip -qt "$archive"
done
