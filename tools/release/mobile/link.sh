#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Native SDK consumers can link either provider without fetching codec binaries.
source "$(dirname "$0")/target.sh"
cd "$b"
archives=(core.a "$prefix/lib/libdav1d.a" "$prefix/lib/libaom.a")
if [[ $system == android ]]; then
    # MRI ADDLIB includes all members, including identically named objects.
    {
        echo "CREATE libheif_static.a"
        for lib in "${archives[@]}"; do echo "ADDLIB $lib"; done
        echo SAVE; echo END
    } | "$AR" -M
    "$strip" --strip-debug libheif_static.a
    "$CC" -shared -o libheif.so -Wl,-soname,libheif.so -Wl,--no-undefined -Wl,--gc-sections \
        -Wl,-z,max-page-size=16384 -Wl,-z,relro,-z,now -Wl,--version-script,"$work/android.map" \
        -Wl,--whole-archive core.a -Wl,--no-whole-archive "$prefix/lib/libdav1d.a" "$prefix/lib/libaom.a" \
        -llog -ldl -lm
    "$strip" --strip-unneeded libheif.so
    "$nm" -D -g --defined-only -j libheif.so | sort > shared.exports
    "$nm" -g --defined-only -j libheif_static.a 2>/dev/null | grep -E '^heif_[A-Za-z_0-9]+$' | grep -v '^heif_rs_' | sort > static.exports
    for mode in shared static; do
        if [[ $mode == shared ]]; then libs=(-L. -lheif); else libs=(-DLIBHEIF_STATIC_BUILD libheif_static.a); fi
        "$CC" -std=c11 -I"$work/headers" "$src/benchmarks/c-api/p171_select.c" "${libs[@]}" \
            -llog -ldl -lm -Wl,-z,max-page-size=16384 -o "c-$mode"
        "$CXX" -std=c++17 -static-libstdc++ -I"$work/headers" "$src/benchmarks/c-api/p201_linkage.cc" \
            "${libs[@]}" -llog -ldl -lm -Wl,-z,max-page-size=16384 -o "cpp-$mode"
        "$CC" -std=c11 -O2 -I"$work/headers" "$here/cancel.c" "${libs[@]}" \
            -llog -ldl -lm -Wl,-z,max-page-size=16384 -o "cancel-$mode"
        "$CC" -std=c11 -I"$work/headers" "$here/roundtrip.c" "${libs[@]}" \
            -llog -ldl -lm -Wl,-z,max-page-size=16384 -o "roundtrip-$mode"
    done
    "$CC" -fPIC -O2 -fvisibility=hidden -shared -Wl,-soname,libheif_jni.so \
        -Wl,--no-undefined -Wl,-z,max-page-size=16384 -Wl,-z,relro,-z,now \
        -I"$work/headers" "$here/android/jni.c" -L. -lheif -ljnigraphics -o libheif_jni.so
    "$strip" --strip-unneeded libheif_jni.so
    python3 "$here/android/elf.py" "$b" "$abi"
else
    xcrun libtool -static -o libheif.a "${archives[@]}"
    "$CC" -dynamiclib -Wl,-install_name,@rpath/libheif.framework/libheif \
        -Wl,-current_version,1.23.7 -Wl,-compatibility_version,1.0.0 \
        -Wl,-exported_symbols_list,"$work/ios.exports" -Wl,-dead_strip \
        -Wl,-force_load,core.a "$prefix/lib/libdav1d.a" "$prefix/lib/libaom.a" \
        -framework Security -framework CoreFoundation -liconv -lresolv -o libheif
    "$nm" -gUj libheif | sed 's/^_//' | sort > shared.exports
    "$nm" -gUj libheif.a 2>/dev/null | grep -E '^_heif_[A-Za-z_0-9]+$' | sed 's/^_//' | grep -v '^heif_rs_' | sort > static.exports
    otool -L libheif
    if otool -L libheif | grep -E '(/Users/|/opt/|/usr/local|lib(de265|dav1d|x265|aom)[.])'; then exit 1; fi
fi
for mode in shared static; do
    diff -u "$work/exports" "$mode.exports"
    echo "$target $mode 466 stable C symbols"
done
