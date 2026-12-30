#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Build dav1d and the AV1 encoder as PIC archives for one target.
source "$(dirname "$0")/target.sh"
# NASM 3 knows how to emit the simulator's LC_BUILD_VERSION. Supply it
# when assembling each object, before either archive or dylib is linked.
if [[ $target == x86_64-apple-ios ]]; then
    mkdir -p "$b/tools"
    assembler=$(command -v nasm)
    printf '%%pragma macho build_version iossimulator,%s\n' "${ios_min//./,}" > "$b/ios.inc"
    cat > "$b/tools/nasm" <<EOF
#!/bin/sh
# libaom 3.13.1 looks for both -Ox and macho64 in the old -hf output.
if [ "\$*" = "-hf" ]; then
    "$assembler" -h -O && "$assembler" -h -f
    exit \$?
fi
exec "$assembler" -P"$b/ios.inc" "\$@"
EOF
    chmod +x "$b/tools/nasm"
    export PATH="$b/tools:$PATH"
    printf 'section .text\nret\n' > "$b/check.asm"
    nasm -f macho64 "$b/check.asm" -o "$b/check.o"
    xcrun otool -l "$b/check.o" > "$b/version.txt"
    grep -Eiq 'platform +(IOSSIMULATOR|7)$' "$b/version.txt"
    grep -F "minos $ios_min" "$b/version.txt"
fi
cat > "$b/cross.ini" <<EOF
[binaries]
c = '$CC'
ar = '$AR'
strip = '$strip'
pkg-config = 'pkg-config'
[host_machine]
system = '$system'
cpu_family = '$cpu'
cpu = '$cpu'
endian = 'little'
[properties]
needs_exe_wrapper = true
[built-in options]
c_args = ['-fPIC', '-fvisibility=hidden']
EOF
meson setup "$b/dav1d" "$work/dav1d-1.5.3" --cross-file "$b/cross.ini" \
    --prefix "$prefix" --libdir lib --buildtype release --default-library static \
    -Denable_tests=false -Denable_tools=false -Denable_examples=false -Denable_docs=false
meson compile -j "$jobs" -C "$b/dav1d"
meson install -C "$b/dav1d"
# Avoid applying the target compiler to helper tools run on the build host.
if [[ $target == x86_64-apple-ios ]]; then
    # libaom 3.13.1 emits ELF for CMAKE_SYSTEM_NAME=iOS. Use its Mach-O toolchain.
    cmake_flags=(
        -DCMAKE_TOOLCHAIN_FILE="$work/libaom-3.13.1/build/cmake/toolchains/x86_64-ios-simulator.cmake"
        -DCMAKE_C_COMPILER_TARGET="$triple" -DCMAKE_CXX_COMPILER_TARGET="$triple"
        -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY)
fi
env -u CC -u AR -u CXX cmake -G Ninja -S "$work/libaom-3.13.1" -B "$b/aom" \
    "${cmake_flags[@]}" -DAOM_TARGET_CPU="$aom_cpu" -DCMAKE_INSTALL_PREFIX="$prefix" \
    -DCMAKE_INSTALL_LIBDIR=lib -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF \
    -DCONFIG_PIC=1 -DCONFIG_AV1_DECODER=0 -DENABLE_EXAMPLES=OFF -DENABLE_TOOLS=OFF \
    -DENABLE_TESTS=OFF -DENABLE_DOCS=OFF -DENABLE_NASM=ON -DCMAKE_POSITION_INDEPENDENT_CODE=ON
cmake --build "$b/aom" --target aom --parallel "$jobs"
mkdir -p "$prefix/include/aom"
cp "$work/libaom-3.13.1"/aom/*.h "$prefix/include/aom/"
cp "$b/aom/libaom.a" "$prefix/lib/"
for file in lib/libdav1d.a lib/libaom.a include/dav1d/dav1d.h include/dav1d/version.h include/aom/aomcx.h; do
    test -s "$prefix/$file"
done
echo "Built dav1d and libaom for $target"
