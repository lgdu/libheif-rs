#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build consumers using only the extracted XCFrameworks, including Swift's Clang importer.
source "$(dirname "$0")/../env.sh"
verify=$work/consumer
mkdir -p "$verify"
prepare_large_grid "$verify/large.heic"
export DEVELOPER_DIR=$(xcode-select -p)
unset CC CXX AR SDKROOT
for form in dynamic static; do
    unzip -q "$out/$sdk-ios-$form.xcframework.zip" -d "$verify/$form"
done
for target in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios; do
    source "$here/target.sh" "$target"
    slice=ios-arm64
    if [[ $platform == iphonesimulator ]]; then slice=ios-arm64_x86_64-simulator; fi
    for form in static dynamic; do
        folder=$verify/$form/libheif.xcframework/$slice
        dest=$verify/$form/$target
        mkdir -p "$dest"
        if [[ $form == dynamic ]]; then
            codesign --verify --strict "$folder/libheif.framework"
            args=(-F "$folder" -framework libheif -Wl,-rpath,"$folder")
            swift=(-F "$folder" -framework libheif -Xlinker -rpath -Xlinker "$folder")
        else
            args=(-DLIBHEIF_STATIC_BUILD -I"$folder/Headers" "$folder/libheif.a"
                -framework Security -framework CoreFoundation -liconv -lresolv)
            swift=(-Xcc -DLIBHEIF_STATIC_BUILD -I "$folder/Headers" "$folder/libheif.a"
                -framework Security -framework CoreFoundation -liconv -lresolv)
        fi
        # A mismatched deployment target in a dependency must also fail here
        # when the library is pulled in by a downstream app.
        args+=(-Wl,-fatal_warnings)
        swift+=(-Xlinker -fatal_warnings)
        swiftc=(xcrun --sdk "$platform" swiftc -O -target "$triple" -sdk "$sdkpath"
                -module-cache-path "$dest/modules")
        "$CC" -std=c11 "$src/benchmarks/c-api/p171_select.c" "${args[@]}" -o "$dest/c"
        "$CXX" -std=c++17 "$src/benchmarks/c-api/p201_linkage.cc" "${args[@]}" -o "$dest/cpp"
        "$CC" -std=c11 -O2 "$here/cancel.c" "${args[@]}" -o "$dest/cancel"
        "$CC" -std=c11 "$here/roundtrip.c" "${args[@]}" -o "$dest/roundtrip"
        SDKROOT="$sdkpath" "${swiftc[@]}" \
            "$here/ios/HeifReader.swift" "$here/ios/Smoke.swift" "${swift[@]}" -o "$dest/swift"
        if [[ $form == dynamic ]]; then
            swift=(-F "$folder" -framework libheif -Xlinker -rpath -Xlinker @executable_path/Frameworks
                   -Xlinker -fatal_warnings)
        fi
        includes=(-F "$folder")
        if [[ $form == static ]]; then includes=(-DLIBHEIF_STATIC_BUILD -I"$folder/Headers"); fi
        "$CC" -std=c11 -O2 -DHEIF_EMBED_PROBE "${includes[@]}" -c "$here/cancel.c" -o "$dest/cancel.o"
        "$CXX" -std=c++17 -O2 "${includes[@]}" -c "$here/ios/GridProbe.cc" -o "$dest/grid.o"
        SDKROOT="$sdkpath" "${swiftc[@]}" \
            -import-objc-header "$here/ios/GridProbe.h" "$here/ios/HeifReader.swift" "$here/ios/Lifecycle.swift" \
            "$dest/cancel.o" "$dest/grid.o" -lc++ "${swift[@]}" -o "$dest/lifecycle"
        for app in c cpp roundtrip swift cancel lifecycle; do
            codesign --force --sign - --timestamp=none "$dest/$app"
            if [[ $form == static ]]; then
                if otool -L "$dest/$app" | grep -q 'libheif.framework'; then exit 1; fi
            else
                otool -L "$dest/$app" | grep -F '@rpath/libheif.framework/libheif'
            fi
        done
        if [[ $platform == iphoneos && -s $verify/large.heic ]]; then
            bash "$here/ios/probe.sh" "$form" "$dest" "$verify/large.heic" "$folder/libheif.framework"
        fi
        echo "$form $target C / C++ / Swift clients linked"
    done
done
# Reuse an installed runtime, never the developer's simulator or its apps.
pair=$(xcrun simctl list devices available -j | python3 -c '
import json,sys
devices = json.load(sys.stdin)["devices"]
print(next(d["deviceTypeIdentifier"]+" "+k for k in sorted(devices, reverse=True) if "iOS-" in k
           for d in devices[k] if d["name"].startswith("iPhone") and d["isAvailable"]))')
read -r kind runtime <<<"$pair"
udid=$(xcrun simctl create "heif-probe-$$" "$kind" "$runtime")
[[ $udid =~ ^[0-9a-fA-F-]{36}$ ]] || exit 1
trap 'xcrun simctl shutdown "$udid" || true; xcrun simctl delete "$udid"' EXIT
xcrun simctl bootstatus "$udid" -b
heic=$upstream/examples/example.heic
avif=$upstream/tests/data/clap_cropped_irot_imir.avif
alpha=$upstream/tests/data/with-alpha-512x512.heic
for form in dynamic static; do
    dest=$verify/$form/aarch64-apple-ios-sim
    for mode in c cpp; do
        xcrun simctl spawn "$udid" "$dest/$mode" libde265 "$heic" |grep -Fx 'libde265 1280x854 9563ad71245621e0'
        xcrun simctl spawn "$udid" "$dest/$mode" dav1d "$avif" |grep -Fx 'dav1d 64x64 9a67e30862ebb142'
        xcrun simctl spawn "$udid" "$dest/$mode" libde265 "$alpha" |grep -Fx 'libde265 512x512 d89e046c853540e3'
    done
    xcrun simctl spawn "$udid" "$dest/roundtrip" "$dest/test.avif"
    xcrun simctl spawn "$udid" "$dest/swift" "$heic" "$avif" "$alpha" | tee "$dest/swift.log"
    grep -F 'Swift reader passed' "$dest/swift.log"
    if [[ -s $verify/large.heic ]]; then
        xcrun simctl spawn "$udid" "$dest/cancel" "$verify/large.heic" | \
            grep -Fx 'retry 8064x6048 100fa22a39ccee22 tiles=192 polls=192'
        xcrun simctl spawn "$udid" "$dest/cpp" libde265 "$verify/large.heic" | \
            grep -Fx 'libde265 8064x6048 100fa22a39ccee22'
        bash "$here/ios/lifecycle.sh" "$udid" "$form" "$dest" "$verify/large.heic" \
            "$verify/$form/libheif.xcframework/ios-arm64_x86_64-simulator/libheif.framework"
    fi
    echo "iOS simulator $form passed"
done
cmp "$verify/dynamic/aarch64-apple-ios-sim/test.avif" "$verify/static/aarch64-apple-ios-sim/test.avif"
