# libheif-rs for Android and iOS

[Downloads](https://github.com/lgdu/libheif-rs/releases/tag/v0.2.0) · [简体中文](README.zh-CN.md)

Open HEIC and AVIF photos with Kotlin or Swift. The native APIs also support AVIF encoding. Each SDK includes the 466 stable C symbols and C++ headers from libheif 1.23.7.

| Platform | Download | Supported architectures |
| --- | --- | --- |
| Android 7.0+ (API 24) | [AAR](https://github.com/lgdu/libheif-rs/releases/download/v0.2.0/libheif-rs-0.2.0-android.aar) with JNI and both Prefab targets | arm64-v8a and x86_64 |
| iOS 14+ | [Dynamic](https://github.com/lgdu/libheif-rs/releases/download/v0.2.0/libheif-rs-0.2.0-ios-dynamic.xcframework.zip) or [static](https://github.com/lgdu/libheif-rs/releases/download/v0.2.0/libheif-rs-0.2.0-ios-static.xcframework.zip) XCFramework | arm64 device, arm64 and x86_64 simulator |

Download the [examples](https://github.com/lgdu/libheif-rs/releases/download/v0.2.0/libheif-rs-0.2.0-mobile-examples.zip) and [checksums](https://github.com/lgdu/libheif-rs/releases/download/v0.2.0/SHA256SUMS-mobile). To verify a file, use its exact name in the command below. Linux users can substitute `sha256sum -c` for `shasum -a 256 -c`.

```sh
file=libheif-rs-0.2.0-android.aar
grep -F "  $file" SHA256SUMS-mobile | shasum -a 256 -c
```

## Android

Put the AAR in the app module's `libs/` directory. In `build.gradle.kts` add the local dependency.

```kotlin
dependencies {
    implementation(files("libs/libheif-rs-0.2.0-android.aar"))
}
```

From a worker thread, pass the encoded bytes to [Heif.decode](https://github.com/lgdu/libheif-rs/blob/main/tools/release/mobile/android/Heif.java). It returns a premultiplied `ARGB_8888` bitmap and throws `IllegalArgumentException` for invalid input.

```kotlin
import android.graphics.Bitmap
import io.github.lgdu.heif.Heif

fun readPhoto(encoded: ByteArray): Bitmap = Heif.decode(encoded)
```

Put the AAR in `android/example/libs/`, open [android/example](android/example) in Android Studio and select a local photo. [MainActivity.kt](android/example/src/main/java/io/github/lgdu/heif/example/MainActivity.kt) decodes it on a worker thread and updates the view on the main thread. The example uses JDK 17, Gradle 8.11.1, SDK 35, NDK r28c and CMake 3.22.1. A Kotlin-only application does not need the native build configuration.

For native clients, enable `buildFeatures { prefab = true }` in the Android block and use one target per library. The example loads two consumers to demonstrate both forms.

```cmake
find_package(libheif CONFIG REQUIRED)
target_link_libraries(my_jni PRIVATE libheif::heif)
# For a static client, replace the line above with the next two lines.
# target_compile_definitions(my_jni PRIVATE LIBHEIF_STATIC_BUILD)
# target_link_libraries(my_jni PRIVATE libheif::heif_static)
```

If distributing only a static native client, exclude the AAR's `libheif.so` and `libheif_jni.so` from the APK. Keep both when using the Kotlin API. The native libraries support 16 KiB page alignment. Use a recent Android Gradle plugin for APK alignment.

## iOS

Unzip **one** variant and add `libheif.xcframework` to your Xcode target. Copy [HeifReader.swift](ios/HeifReader.swift) into the app. Call the reader off the main thread. The returned `CGImage` retains its own RGBA storage.

```swift
import Foundation
import CoreGraphics

func readPhoto(at url: URL) throws -> CGImage {
    try HeifReader.decode(Data(contentsOf: url))
}
```

- For a dynamic framework choose **Embed & Sign**. Xcode signs it with the app's identity.
- For the archive choose **Do Not Embed**. Link `Security`, `CoreFoundation`, `libiconv` and `libresolv`. Define `LIBHEIF_STATIC_BUILD` for C and C++ clients.
- Both variants import as `libheif`. For Swift Package Manager's `binaryTarget`, use `libheif` as the name and the matching ZIP digest from `SHA256SUMS-mobile`.

## Native APIs and dependencies

Include `<libheif/heif.h>` in C or `<libheif/heif_cxx.h>` in C++17. See [roundtrip.c](roundtrip.c) for AVIF encoding with explicit SharpYUV downsampling and decoding. The examples select an 8-bit primary image and limit inputs to 128 MiB and 64 million pixels. Use the native APIs for other output depths, sequences and color management.

| Operation | Included in both mobile SDKs |
| --- | --- |
| HEIC decode | libde265-rs v0.1.2 |
| AVIF decode | dav1d 1.5.3 |
| AVIF encode | libaom 3.13.1 encoder |
| SharpYUV downsampling | [sharpyuv-rs at 3cd5f96](https://github.com/lgdu/sharpyuv-rs/tree/3cd5f96d67e7a560e0f00bd73621c4e7042e58da) when selected |

**HEIC encoding is unavailable out of the box.** The optional adapter looks for an already linked, globally visible `x265_api_get_199`. No x265 encoder binary or filesystem plugin loader is shipped. Check `heif_have_encoder_for_format(heif_compression_HEVC)` before use. Review licensing and patent requirements for any codecs you supply.

## Rebuild

The [mobile source archive](https://github.com/lgdu/libheif-rs/releases/download/v0.2.0/libheif-rs-0.2.0-mobile-source.tar.gz) contains the locked core, dependency sources, headers and build scripts. Extract it, change to its root and use a fresh output directory for each build. The scripts use Rust 1.85.0, Python 3.11+, Meson 1.7.2, Ninja, CMake, pkg-config and NASM. The v0.2.0 archive also uses Yasm for the Intel simulator. Current checkouts use NASM 3 with Mach-O build version support for this slice. The build checks the platform tag before assembling the codecs. Install the platform tools and Rust targets shown in `workflows/` first. When building from Git, start in `tools/release/mobile/` of a full clone with the release commit available. The first Git build downloads and checks the inputs.

```sh
export RUSTUP_TOOLCHAIN=1.85.0
export MOBILE_WORK="$(mktemp -d)"
# Linux with ANDROID_HOME and ANDROID_NDK_HOME set
bash android/build.sh
# Or on Apple Silicon with Xcode and an iOS simulator installed
# bash ios/build.sh
ls "$MOBILE_WORK/dist"
```

The source archive supports offline native builds with preinstalled tools. Android's optional consumer test downloads Gradle and resolves plugins. Run `android/consumer.sh` and `android/verify.sh` after building to test on a fresh x86-64 emulator with KVM. The iOS build links all three slices and runs the arm64 simulator clients.

Keep the SDK notices and comply with LGPL-3.0-or-later when redistributing the covered libraries. Static applications may need to provide relinkable object files and installation information. See [NOTICE.txt](NOTICE.txt).

## Testing a development checkout

The default build pins the core to `v0.2.0`. In a Git checkout, use a fresh `MOBILE_WORK` and set `MOBILE_CORE=checkout` to run the same consumers against the committed HEAD with the pinned codec dependencies. Offline source bundles only support the release build.

Select `candidate` in either manual mobile workflow to build `mobile-android-candidate` or `mobile-ios-candidate`. These artifacts are excluded from release staging. Check `META-INF/libheif-rs/COMMIT` in the AAR or the root `COMMIT` in the XCFramework for the actual core revision.

### Cancelling a decode

Keep exactly one AAR in the Android example's `libs/` directory, with its original filename. For `libheif-rs-0.2.0-android.aar`, Gradle picks an adapter that checks for cancellation before and after the call. The development AAR also supports `Heif.decode(bytes, signal)` with a fresh `android.os.CancellationSignal`. The method owns its cancel listener for the duration of the call and throws `OperationCanceledException` on cancellation.

With the Swift wrapper in the checkout, pass a new `HeifReader.Cancellation()` to `HeifReader.decode(data, cancellation: token)`. Call `token.cancel()` from another thread to request a `CancellationError`. On both platforms use a separate token for each request and discard stale results. Native cancellation is cooperative between tiles. A codec call in progress may finish first.

### Replaying on a dedicated device

From `tools/release/mobile` in a full clone, follow the toolchain instructions above. Use a fresh `MOBILE_WORK` per platform and export `MOBILE_CORE=checkout` before building. The test apps include a digest-checked public 8064 × 6048 HEIC. Keep these test apps local.

On an empty Android test device, enable USB debugging and specify the serial. The last command launches the test app, sends Home and brings the app back to the foreground.

```sh
bash android/build.sh
bash android/consumer.sh
bash android/native.sh "${SERIAL:?set a test device serial}"
adb -s "$SERIAL" install -t "$MOBILE_WORK/test.apk"
bash android/lifecycle.sh "$SERIAL"
```

On iOS, optionally set the bundle ID prefix in `HEIF_PROBE_ID` before running `bash ios/build.sh`. It creates and disposes of its own simulator. The device test bundles at `$MOBILE_WORK/consumer/{static,dynamic}/aarch64-apple-ios/Probe.app` have the ID suffixes `.static` and `.dynamic`. Use matching local provisioning profiles, entitlements and a development signing identity to sign and install on a registered device. Sign the embedded dynamic framework first. The generated ad hoc signatures alone cannot install the apps on a phone.

The API 35 emulator also releases the hidden preview, stops the app's background process and checks restoration of the selected URI. The iOS ARM64 simulator test explicitly invokes the memory warning delegate and restarts each consumer. Both check the restored 8064 × 6048 image against the same RGBA hash. These checks exercise application recovery. They cannot measure physical memory pressure or HDR panel output.

Launch each app, wait for `ready`, background it and bring it back. Check the displayed photo and the sandbox file `Documents/events.txt`. Expect `ready`, `background`, `cancelled`, `native 192 100fa22a39ccee22`, then `resumed 8064x6048 100fa22a39ccee22`. Record the device model, OS, linkage and outcome separately from build and simulator results.
