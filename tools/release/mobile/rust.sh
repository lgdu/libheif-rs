#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
source "$(dirname "$0")/target.sh"
# The normal build scripts ask pkg-config for codec headers. The final link
# below uses local archives explicitly and never searches host libraries.
mkdir -p "$prefix/lib/pkgconfig" "$prefix/include/upstream"
for dep in dav1d:1.5.3 aom:3.13.1 x265:3.5 libde265:1.1.3; do
    name=${dep%:*}
    cat > "$prefix/lib/pkgconfig/$name.pc" <<EOF
prefix=$prefix
libdir=$prefix/lib
includedir=$prefix/include
Name: $name
Description: mobile $name adapter
Version: ${dep#*:}
EOF
done
cp "$here/x265.h" "$prefix/include/"
cp "$work/x265_3.5/source/x265.h" "$prefix/include/upstream/"
sed 's/[$][{]X265_BUILD[}]/199/g' "$work/x265_3.5/source/x265_config.h.in" > "$prefix/include/upstream/x265_config.h"
export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig" PKG_CONFIG_PATH="$prefix/lib/pkgconfig"
export CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="$work/target"
# A fresh source extraction changes directory names but not source locations.
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$work=/libheif-rs/mobile"
unset HEIF_RS_DISABLED HEIF_RS_SHARPYUV_DIR HEIF_RS_STATIC_SHARPYUV
if [[ $system == darwin ]]; then
    export IPHONEOS_DEPLOYMENT_TARGET=$ios_min
fi
cd "$work/wrapper"
cargo build --offline --release --locked --target "$target"
cp "$CARGO_TARGET_DIR/$target/release/libheif_mobile.a" "$b/core.a"
if [[ $system == darwin ]]; then
    # Rust 1.85 ships compiler-rt C/assembly objects built for iOS 17.2.
    # Drop only those duplicates. Let the installed Xcode toolchain provide
    # compiler-rt for the actual deployment target, as it does for C clients.
    libdir=$(rustc --target "$target" --print target-libdir)
    builtins=("$libdir"/libcompiler_builtins-*.rlib)
    test "${#builtins[@]}" = 1
    "$AR" -t "${builtins[0]}" > "$b/rt-members.txt"
    "$AR" -t "$b/core.a" > "$b/core-members.txt"
    objects=()
    while IFS= read -r member; do
        objects+=("$member")
    done < <(awk 'NR==FNR {rt[$0]=1; next} ($0 in rt) && /^[a-f0-9]+-[a-zA-Z0-9_]+[.]o$/ {print}' \
        "$b/rt-members.txt" "$b/core-members.txt")
    if (( ${#objects[@]} )); then
        "$AR" -d "$b/core.a" "${objects[@]}"
        xcrun ranlib "$b/core.a"
        echo "Using Xcode compiler-rt for ${#objects[@]} compiler builtin objects"
    fi
fi
echo "Built heif-capi with libde265-rs for $target"
