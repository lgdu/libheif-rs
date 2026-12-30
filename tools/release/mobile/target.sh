#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
target=${1:?expected a Rust Android or Apple target}
b=$work/build/$target
prefix=$b/prefix
mkdir -p "$prefix/lib" "$prefix/include"
case $target in
    aarch64-linux-android|x86_64-linux-android)
        system=android
        abi=arm64-v8a; cpu=aarch64; aom_cpu=arm64
        if [[ $target == x86_64-* ]]; then abi=x86_64; cpu=x86_64; aom_cpu=x86_64; fi
        ndk=${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME to the r28c directory}
        grep -Eq '^Pkg.Revision *= *28\.2\.13676358' "$ndk/source.properties"
        tool=$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin
        export CC=$tool/$target$api-clang CXX=$tool/$target$api-clang++ AR=$tool/llvm-ar
        strip=$tool/llvm-strip
        nm=$tool/llvm-nm
        cmake_flags=(-DCMAKE_TOOLCHAIN_FILE="$ndk/build/cmake/android.toolchain.cmake"
            -DANDROID_PLATFORM="android-$api" -DANDROID_ABI="$abi" -DANDROID_STL=c++_static)
        ;;
    aarch64-apple-ios|aarch64-apple-ios-sim|x86_64-apple-ios)
        system=darwin; cpu=aarch64; aom_cpu=arm64; arch=arm64
        platform=iphoneos; suffix=""
        if [[ $target != aarch64-apple-ios ]]; then platform=iphonesimulator; suffix=-simulator; fi
        if [[ $target == x86_64-* ]]; then arch=x86_64; cpu=x86_64; aom_cpu=x86_64; fi
        triple=$arch-apple-ios$ios_min$suffix
        sdkpath=$(xcrun --sdk "$platform" --show-sdk-path)
        # The core x265 bridge sets _POSIX_C_SOURCE before any headers. Ask
        # the Apple SDK for its extensions too, including RTLD_DEFAULT.
        for name in clang clang++; do
            cat > "$b/$name" <<EOF
#!/bin/sh
exec "$(xcrun --sdk "$platform" -f "$name")" -target "$triple" -isysroot "$sdkpath" -D_DARWIN_C_SOURCE=1 "\$@"
EOF
            chmod +x "$b/$name"
        done
        export CC=$b/clang CXX=$b/clang++ AR=$(xcrun -f ar)
        strip=$(xcrun -f strip)
        nm=$(xcrun -f nm)
        cmake_flags=(-DCMAKE_SYSTEM_NAME=iOS -DCMAKE_OSX_SYSROOT="$sdkpath" -DCMAKE_OSX_ARCHITECTURES="$arch"
            -DCMAKE_OSX_DEPLOYMENT_TARGET="$ios_min" -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY)
        ;;
    *) echo "Unsupported mobile target $target" >&2; exit 2;;
esac
test -x "$CC"; test -x "$AR"
