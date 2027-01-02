# libheif-rs SDK for macOS and Windows

The package supplies libheif 1.23.7 headers and the Rust C ABI. See `BUILD` for the exact source revision, platform, compiler and codec versions. Install the matching libde265, x265, dav1d and libaom packages through Homebrew on Apple Silicon or MSYS2 UCRT64 on Windows. The Linux release SDK uses its own bundled HEVC decoder.

Download the archive for your platform and the release `SHA256SUMS` to the same directory. Install the codec dependencies, verify the download, then extract both libraries.

**macOS on Apple Silicon**

```sh
brew install pkgconf aom dav1d libde265 x265
sdk=libheif-rs-0.3.0-macos-arm64-sdk
grep -F "  $sdk.tar.gz" SHA256SUMS | shasum -a 256 -c
tar -xzf "$sdk.tar.gz"
```

**Windows x86-64 in the MSYS2 UCRT64 shell**

```sh
pacman -S --needed mingw-w64-ucrt-x86_64-{pkgconf,aom,dav1d,libde265,x265}
sdk=libheif-rs-0.3.0-windows-x86_64-gnu-sdk
grep -F "  $sdk.tar.gz" SHA256SUMS | sha256sum --check
tar -xzf "$sdk.tar.gz"
```

Set `CMAKE_PREFIX_PATH` to the extracted directory. With CMake 3.21 or newer use `find_package(libheif 1.23.7 CONFIG REQUIRED)` and link one target per application.

| Target | macOS arm64 | Windows x86-64 GNU |
| --- | --- | --- |
| `libheif::heif` | `lib/libheif.dylib` | `bin/heif.dll` via `lib/libheif.dll.a` |
| `libheif::heif_static` | `lib/libheif.a` | `lib/libheif.a` |

The static target supplies `LIBHEIF_STATIC_BUILD` and links native dependencies. Codecs can still be shared libraries. Keep the DLL beside the executable or add the SDK's `bin` directory to `PATH`. The macOS package also includes an ad hoc signed `Frameworks/heif.framework`. Configure your application's run path for its dylib or framework and sign it for distribution.

For pkg-config, add the package's `lib/pkgconfig` directory to `PKG_CONFIG_PATH`. Select `libheif` or `libheif-static` explicitly. The Windows import library is used only by shared clients. The Windows build targets the MinGW GNU ABI.

Static clients find the four codec libraries in the consumer's environment. Install their development packages and keep the corresponding `.pc` files discoverable with `pkg-config`. For a custom prefix, add its `lib/pkgconfig` to `PKG_CONFIG_PATH` before configuring the application. CMake can also link from the toolchain's normal library search path. Shared clients do not need codec development headers to compile.

Check files with `shasum -a 256 -c SHA256SUMS` on macOS or `sha256sum -c SHA256SUMS` in MSYS2. For redistribution, review the LGPL relinking and source requirements, the bundled Rust notices and the licenses of the codecs you distribute.
