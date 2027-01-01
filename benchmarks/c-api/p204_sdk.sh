#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after p193_snapshot.sh's original-codec check in the offline build VM.
# The SDK uses the pinned Rust decoder. A second library opts into discovery.
set -euo pipefail
cd "$(dirname "$0")/../.."
out=$(realpath -m "${1:?result directory}")
cache=$(realpath "${2:?archive cache}")
vendor=$(realpath "${3:?vendored workspace}")
arch=$(uname -m)
mkdir "$out"
unset PKG_CONFIG_PATH LD_LIBRARY_PATH LIBRARY_PATH CARGO_TARGET_DIR
export HEIF_SDK_CACHE="$cache" HEIF_SDK_VENDOR="$vendor" CARGO_NET_OFFLINE=true
bash tools/release/linux-sdk.sh "$out"
archives=("$out"/libheif-rs-*-linux-"$arch"-gnu-sdk.tar.gz)
test "${#archives[@]}" = 1
archive=${archives[0]}
work=$(mktemp -d "$PWD/target/relocate.XXXXXXXX")
mkdir "$work/installed SDK" "$work/rust"
sdk="$work/installed SDK"
tar -xzf "$archive" --strip-components=1 -C "$sdk"
test "$(cat "$sdk/COMMIT")" = "$(git rev-parse HEAD)"
bash "$sdk/verify-sdk.sh"
python3 benchmarks/c-api/p201_linkage.py --prefix "$sdk" --sharp --archive-plugin-data
cp -L "$sdk/lib/libheif.so.1" "$work/rust/"
# The harness copies the library into a per-process plugin directory, outside
# the relocated SDK. Point the loader at that SDK's libde265.so.0 explicitly.
decoder="$sdk/libde265-rs/lib"
export PKG_CONFIG_PATH="$decoder/pkgconfig" LD_LIBRARY_PATH="$decoder" LIBRARY_PATH="$decoder"
export C_API_WORK="$work" CARGO_TARGET_DIR="$work/automatic"
bash benchmarks/c-api/p193_plugins.sh
cp "$work/p193-plugins.csv" "$out/plugins.csv"
{
    echo 'arch,commit,archive,shared,static,decoder,discovery,inputs,manifest'
    printf '%s,%s' "$arch" "$(cat "$sdk/COMMIT")"
    for file in "$archive" "$sdk/lib/libheif.so.1" "$sdk/lib/libheif.a" \
                "$decoder/libde265.so.0" "$work/automatic/release/libheif.so" \
                "$sdk/INPUTS.sha256" "$sdk/SHA256SUMS"; do
        printf ',%s' "$(sha256sum "$file" | cut -d ' ' -f1)"
    done
    echo
} > "$out/default-sdk.csv"
(cd "$out"; sha256sum *.tar.gz > SDK.sha256; sha256sum --check --strict SDK.sha256)
cat "$out/default-sdk.csv"
