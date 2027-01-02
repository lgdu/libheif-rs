# libheif-rs 示例

[English](README.md) · [下载 SDK](https://github.com/lgdu/libheif-rs/releases/tag/v0.3.0)

## Android

用 [Kotlin 应用](../tools/release/mobile/android/example)打开本地 HEIC 或 AVIF 照片。[MainActivity.kt](../tools/release/mobile/android/example/src/main/java/io/github/lgdu/heif/example/MainActivity.kt) 读取选中的文件，在后台线程调用 `Heif.decode`，再回到主线程显示位图。

1. 将 [AAR](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-android.aar) 下载到 `tools/release/mobile/android/example/libs/`。如果目录不存在，先创建它。
2. 用 Android Studio 打开 `tools/release/mobile/android/example/`，在 Android 7.0 或更高版本上运行，选择一张照片。

应用会在启动时检查两个 Prefab 模块。可以分别查看 [C 静态链接](../tools/release/mobile/android/example/client.c)、[C++ 动态链接](../tools/release/mobile/android/example/client.cpp)和 [CMake 配置](../tools/release/mobile/android/example/CMakeLists.txt)。仅用 Kotlin 时，按 [AAR 接入指南](../tools/release/mobile/README.zh-CN.md#android)操作即可。

## iOS

在 Xcode 中将 [HeifReader.swift](../tools/release/mobile/ios/HeifReader.swift) 和一个 [XCFramework](../tools/release/mobile/README.zh-CN.md#ios) 加入 iOS 14 或更高版本的应用。在后台线程调用 `try HeifReader.decode(data)` 即可得到 `CGImage`。

[Smoke.swift](../tools/release/mobile/ios/Smoke.swift) 是独立的模拟器测试，自带程序入口。请将它留在应用目标之外。

## 更多示例

| 任务 | 源码 |
| --- | --- |
| 在移动端使用 SharpYUV 编码 AVIF，再解码验证 | [C 编解码示例](../tools/release/mobile/roundtrip.c) |
| 对比 Linux 动态和静态链接的客户端 | [CMake 项目](cmake) |
| 用 Rust 解码静图 | [HEIC](../crates/heif-heic/examples/decode-heic.rs) · [AVIF](../crates/heif-avif/examples/decode.rs) |
| 用 Rust 编码静图 | [HEIC](../crates/heif-heic/examples/encode-heic.rs) · [AVIF](../crates/heif-avif/examples/encode-avif.rs) |

移动端 SDK 的测试和[示例下载包](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-mobile-examples.zip)共用 [tools/release/mobile](../tools/release/mobile) 下的源码。
