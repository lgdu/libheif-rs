#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Share the exact C/C++ checks between the emulator and a named test phone.
# No package installation, network access, media library or log access.
source "$(dirname "$0")/../env.sh"
serial=${1:?pass a dedicated device serial}
on_device() {
    adb -s "$serial" "$@"
}
test "$(on_device get-state)" = device
abi=$(on_device shell getprop ro.product.cpu.abi | tr -d '\r')
case $abi in
    arm64-v8a) target=aarch64-linux-android ;;
    x86_64) target=x86_64-linux-android ;;
    *) echo "Expected an arm64-v8a or x86_64 system" >&2; exit 2 ;;
esac
echo "$abi API $(on_device shell getprop ro.build.version.sdk) page size $(on_device shell getconf PAGE_SIZE)"
local_copy=$(mktemp -d "$work/replay.XXXXXXXX")
dir=$(on_device shell mktemp -d /data/local/tmp/heif.XXXXXXXX | tr -d '\r')
[[ $dir =~ ^/data/local/tmp/heif\.[a-zA-Z0-9]{8}$ ]] || exit 1
cleanup() {
    on_device shell "cd $dir && rm -f libheif.so c-* cpp-* roundtrip-* cancel-* test.heic test.avif alpha.heic large.heic shared.avif static.avif" || true
    on_device shell rmdir "$dir" || true
}
trap cleanup EXIT
cd "$work/build/$target"
on_device push libheif.so {c,cpp,roundtrip,cancel}-{shared,static} "$work"/app/src/debug/assets/{test.heic,test.avif,alpha.heic} \
    "$dir/"
large="$work/app/src/debug/assets/large.heic"
if [[ -s $large ]]; then on_device push "$large" "$dir/large.heic"; fi
on_device shell "cd $dir && chmod 755 c-* cpp-* roundtrip-* cancel-*"
for mode in shared static; do
    prefix="cd $dir && export LD_LIBRARY_PATH=$dir &&"
    for client in c cpp; do
        on_device shell "$prefix ./$client-$mode libde265 test.heic" | tr -d '\r' | grep -Fx 'libde265 1280x854 9563ad71245621e0'
        on_device shell "$prefix ./$client-$mode dav1d test.avif" | tr -d '\r' | grep -Fx 'dav1d 64x64 9a67e30862ebb142'
        on_device shell "$prefix ./$client-$mode libde265 alpha.heic" | tr -d '\r' | grep -Fx 'libde265 512x512 d89e046c853540e3'
    done
    if [[ -s $large ]]; then
        on_device shell "$prefix ./cancel-$mode large.heic" | tr -d '\r' | \
            grep -Fx 'retry 8064x6048 100fa22a39ccee22 tiles=192 polls=192'
        on_device shell "$prefix ./cpp-$mode libde265 large.heic" | tr -d '\r' | \
            grep -Fx 'libde265 8064x6048 100fa22a39ccee22'
    fi
    on_device shell "$prefix ./roundtrip-$mode $mode.avif"
    on_device pull "$dir/$mode.avif" "$local_copy/$mode.avif"
done
cmp "$local_copy/shared.avif" "$local_copy/static.avif"
echo "$abi shared and static C/C++ replay passed"
