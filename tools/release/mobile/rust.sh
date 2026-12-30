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
unset HEIF_RS_DISABLED HEIF_RS_SHARPYUV_DIR HEIF_RS_STATIC_SHARPYUV
if [[ $system == darwin ]]; then
    export IPHONEOS_DEPLOYMENT_TARGET=$ios_min
fi
cd "$work/wrapper"
cargo build --offline --release --locked --target "$target"
cp "$CARGO_TARGET_DIR/$target/release/libheif_mobile.a" "$b/core.a"
echo "Built heif-capi with libde265-rs for $target"
