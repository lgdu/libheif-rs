# Android 和 iOS 开发包

[下载 v0.3.0](https://github.com/lgdu/libheif-rs/releases/tag/v0.3.0) · [English](README.md)

两个移动端 SDK 都能直接解码 HEIC 和 AVIF，也能通过 C/C++ 接口编码 AVIF。随包提供 libheif 1.23.7 的 466 个稳定 C 符号和 C++ 头文件。

| 平台 | 下载 | 架构 |
| --- | --- | --- |
| Android 7.0 及以上（API 24） | [AAR，含 JNI 和两个 Prefab 模块](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-android.aar) | arm64-v8a、x86_64 |
| iOS 14 及以上 | [动态 XCFramework](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-ios-dynamic.xcframework.zip) 或 [静态 XCFramework](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-ios-static.xcframework.zip) | arm64 真机，arm64 和 x86_64 模拟器 |

下载 [Kotlin、Swift 和 C/C++ 示例](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-mobile-examples.zip) 和 [SHA-256 校验文件](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/SHA256SUMS-mobile)。把下面命令的文件名换成实际下载的文件即可校验。

```sh
file=libheif-rs-0.3.0-android.aar
grep -F "  $file" SHA256SUMS-mobile | shasum -a 256 -c
```

## Android

将 AAR 放在应用模块的 `libs/` 下，在 `build.gradle.kts` 中加入依赖。

```kotlin
dependencies {
    implementation(files("libs/libheif-rs-0.3.0-android.aar"))
}
```

在后台线程调用 `Heif.decode` 即可获得预乘 Alpha 的 `ARGB_8888` 位图。无效输入会抛出 `IllegalArgumentException`。

```kotlin
import android.graphics.Bitmap
import io.github.lgdu.heif.Heif

fun readPhoto(encoded: ByteArray): Bitmap = Heif.decode(encoded)
```

[Android 示例项目](android/example)通过系统文件选择器打开本地照片。[MainActivity.kt](android/example/src/main/java/io/github/lgdu/heif/example/MainActivity.kt) 展示了如何在后台线程解码，再回到主线程显示图片。把 AAR 放进 `android/example/libs/`，用 Android Studio 打开 `android/example/`。示例使用 JDK 17、Gradle 8.11.1、SDK 35、NDK r28c 和 CMake 3.22.1。只用 Kotlin 接口的应用可以跳过 CMake 和 Prefab。

C/C++ 客户端需在 Android 配置中启用 `buildFeatures { prefab = true }`。用 `find_package(libheif CONFIG REQUIRED)` 查找库，链接 `libheif::heif` 或 `libheif::heif_static`。静态链接时定义 `LIBHEIF_STATIC_BUILD`。只用静态库的原生应用可从 APK 中排除 `libheif.so` 和 `libheif_jni.so`。Kotlin 接口需要保留这两个文件。[CMake 示例](android/example/CMakeLists.txt)

## iOS

动态包和静态包二选一。解压后将 `libheif.xcframework` 和 [HeifReader.swift](ios/HeifReader.swift) 加入 Xcode 目标，在后台线程读取照片。返回的 `CGImage` 独立持有像素内存。

```swift
import Foundation
import CoreGraphics

func readPhoto(at url: URL) throws -> CGImage {
    try HeifReader.decode(Data(contentsOf: url))
}
```

- 动态包选择 **Embed & Sign**，由 Xcode 使用应用的签名身份重新签名。
- 静态包选择 **Do Not Embed**，链接 `Security`、`CoreFoundation`、`libiconv` 和 `libresolv`。C/C++ 客户端需定义 `LIBHEIF_STATIC_BUILD`。
- 两个包的模块名都为 `libheif`。Swift Package Manager 的 `binaryTarget` 可直接使用相应 ZIP 的 SHA-256 值。

## 随包依赖与限制

HEIC 解码使用 libde265-rs v0.1.2，AVIF 解码使用 dav1d 1.5.3，AVIF 编码使用 libaom 3.13.1。显式选择 SharpYUV 降采样时使用 [sharpyuv-rs v0.1.0](https://github.com/lgdu/sharpyuv-rs/tree/c76d2898ac275b73dda87be421ed7607d877a7f1)。这些库已编入移动端 SDK，应用无需另装。可参考 [AVIF 编码示例](roundtrip.c)。

**默认不提供 HEIC 编码。** 包里没有 x265 编码器二进制，也不从文件系统加载插件。如已另行取得合适授权，可由宿主提供全局可见的 `x265_api_get_199`，调用 `heif_have_encoder_for_format(heif_compression_HEVC)` 检查是否可用。

Kotlin 和 Swift 示例读取 8 位主图，限制为 128 MiB 输入和 6400 万像素。高位深、动画和色彩管理可使用 `<libheif/heif.h>` 或 `<libheif/heif_cxx.h>`。

[移动端源码包](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-mobile-source.tar.gz)包含固定版本的核心、依赖源码和构建脚本。安装好平台工具链后可[离线构建原生库](README.md#rebuild)。分发时应保留[许可声明](NOTICE.txt)，并核对 LGPL 对源码、重新链接及安装信息的要求，以及所用编解码器的许可和专利条款。

## 验证开发中的核心

v0.2.0 源码包用 Yasm 构建 Intel 模拟器切片。当前仓库使用支持 Mach-O 平台版本信息的 NASM 3，编译前会验证目标平台标记。

默认构建仍固定在 `v0.3.0`。在完整 Git 仓库中使用新的 `MOBILE_WORK` 目录，设置 `MOBILE_CORE=checkout`，可用当前 HEAD 的已提交源码和相同的编解码器依赖验证示例。离线源码包只支持固定版本。

手动运行 Android 或 iOS 工作流时可勾选 `candidate`。验证产物名为 `mobile-android-candidate` 和 `mobile-ios-candidate`。发布时只接收审核通过、与桌面包来自同一个 main 提交的产物。AAR 的 `META-INF/libheif-rs/COMMIT` 和 XCFramework 根目录的 `COMMIT` 标明实际核心提交。

### 取消一次解码

示例也支持旧版 v0.2.0。Android 示例的 `libs/` 里只放一个 AAR 并保留原文件名。Gradle 为 `libheif-rs-0.2.0-android.aar` 选择只在调用前后检查取消的适配器。v0.3.0 AAR 另外提供 `Heif.decode(bytes, signal)`，传入新的 `android.os.CancellationSignal`。该调用独占信号的监听器，取消会抛出 `OperationCanceledException`。

使用仓库里的 Swift 封装时，创建 `HeifReader.Cancellation()` 并传给 `HeifReader.decode(data, cancellation: token)`。从其他线程调用 `token.cancel()`，解码会抛出 `CancellationError`。两端均应每次解码使用新令牌，拒绝显示过期请求的结果。原生取消会在图块之间检查，正在执行的单次编解码器调用可能先完成。

### 在专用测试机上复核

在完整仓库的 `tools/release/mobile` 目录按上面的工具链要求构建，每个平台设置单独的 `MOBILE_WORK`，并在构建前导出 `MOBILE_CORE=checkout`。测试读入校验过的公开 8064 × 6048 HEIC，调试应用会携带这份样本。不要分发测试应用或将它当作 SDK。

Android 使用空白测试机，需允许 USB 调试并指定序列号。最后一条命令会启动测试应用、按 Home 键并返回前台。

```sh
bash android/build.sh
bash android/consumer.sh
bash android/native.sh "${SERIAL:?请指定测试设备}"
adb -s "$SERIAL" install -t "$MOBILE_WORK/test.apk"
bash android/lifecycle.sh "$SERIAL"
```

iOS 运行 `bash ios/build.sh`，可预先指定 `HEIF_PROBE_ID` 作为测试包名前缀。测试只创建并清理自己的临时模拟器。真机测试包位于 `$MOBILE_WORK/consumer/{static,dynamic}/aarch64-apple-ios/Probe.app`，两个包名分别带有 `.static` 和 `.dynamic` 后缀。开发者须使用本地匹配的描述文件、授权和签名身份签名并安装到已登记设备，动态包先签内嵌框架。脚本生成的临时签名不能直接安装到手机。

API 35 模拟器测试会释放隐藏的预览图、结束后台进程，再检查选择的 URI 能否恢复。iOS ARM64 模拟器测试会调用内存警告回调，再分别重启动态和静态测试应用。两端均检查恢复后的 8064 × 6048 图像与参考 RGBA 散列是否一致。此项只验证应用恢复流程，真机内存压力和 HDR 面板显示需单独测量。

分别启动两个包，等显示 `ready` 后退到后台，再返回应用。检查照片和沙盒 `Documents/events.txt`，事件应依次为 `ready`、`background`、`cancelled`、`native 192 100fa22a39ccee22`、`resumed 8064x6048 100fa22a39ccee22`。记录设备型号、系统版本、库形式和结果即可。编译和模拟器成功不能替代真机记录。
