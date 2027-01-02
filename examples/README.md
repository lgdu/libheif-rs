# libheif-rs examples

[简体中文](README.zh-CN.md) · [Download the SDKs](https://github.com/lgdu/libheif-rs/releases/tag/v0.3.0)

## Android

Open a local HEIC or AVIF photo in the [Kotlin app](../tools/release/mobile/android/example). [MainActivity.kt](../tools/release/mobile/android/example/src/main/java/io/github/lgdu/heif/example/MainActivity.kt) reads the selected file, calls `Heif.decode` on a worker thread and displays the resulting bitmap.

1. Download the [AAR](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-android.aar) into `tools/release/mobile/android/example/libs/`. Create the directory if needed.
2. Open `tools/release/mobile/android/example/` in Android Studio. Run the app on Android 7.0 or later and choose a photo.

The project checks both Prefab targets at startup. See [C with the static library](../tools/release/mobile/android/example/client.c), [C++ with the shared library](../tools/release/mobile/android/example/client.cpp) and [CMake](../tools/release/mobile/android/example/CMakeLists.txt). For a Kotlin-only app, follow the [AAR setup](../tools/release/mobile/README.md#android).

## iOS

Add [HeifReader.swift](../tools/release/mobile/ios/HeifReader.swift) and one [XCFramework](../tools/release/mobile/README.md#ios) to your iOS 14+ app in Xcode. Call `try HeifReader.decode(data)` on a background thread to get a `CGImage`.

[Smoke.swift](../tools/release/mobile/ios/Smoke.swift) is a separate simulator test with its own entry point. Keep it out of your app target.

## More examples

| Task | Source |
| --- | --- |
| Encode an AVIF with SharpYUV and decode it on mobile | [C round trip](../tools/release/mobile/roundtrip.c) |
| Compare static and shared Linux clients | [CMake project](cmake) |
| Decode a still in Rust | [HEIC](../crates/heif-heic/examples/decode-heic.rs) · [AVIF](../crates/heif-avif/examples/decode.rs) |
| Encode a still in Rust | [HEIC](../crates/heif-heic/examples/encode-heic.rs) · [AVIF](../crates/heif-avif/examples/encode-avif.rs) |

The mobile SDK tests and the [downloadable examples](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-mobile-examples.zip) use the same sources under [tools/release/mobile](../tools/release/mobile).
