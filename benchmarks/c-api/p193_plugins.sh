#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after native.sh reference with libde265 1.1.3 first on the search path.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath -m "${C_API_WORK:-target/c-api}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
tree=$(realpath "${LIBHEIF_SOURCE:-target/libheif-bench/libheif-1.23.7}")
build=$(realpath -m "${CARGO_TARGET_DIR:-target}")
mkdir -p "$work"
tmp=$(mktemp -d "$work/discovery.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
a="$tmp/path a"
b="$tmp/path b"
mkdir "$a" "$b" "$tmp/rust" "$tmp/automatic" "$tmp/empty"
export LIBHEIF_PLUGIN_PATH="$tmp/empty"
cc=("${CC:-cc}" -std=c11 -Wall -Wextra -Werror -O2 -I"$prefix/include")
src=benchmarks/c-api/p193_plugins.c
"${cc[@]}" -fPIC -shared -DMODULE=0 "$src" -o "$a/a.so"
"${cc[@]}" -fPIC -shared -DMODULE=1 "$src" -o "$b/b.so"
"${cc[@]}" "$src" -Wl,--export-dynamic -L"$prefix/lib" -lheif -pthread -ldl -o "$tmp/test"
"${cc[@]}" benchmarks/c-api/p171_select.c -L"$prefix/lib" -lheif -o "$tmp/select"
if [[ -f "$work/rust/libheif.so.1" ]]; then
    cp -L "$work/rust/libheif.so.1" "$tmp/rust/"
else
    cargo build --release -p heif-capi --locked
    cp "$build/release/libheif.so" "$tmp/rust/libheif.so.1"
fi
# Build unmodified upstream libaom plugins once, separate from the fixture
# directories used for the controlled unload race.
C_API_WORK="$tmp" LIBHEIF_EXTRA= bash benchmarks/c-api/plugins.sh
cargo build --release -p heif-capi --locked --features plugin-discovery
cp "$build/release/libheif.so" "$tmp/automatic/libheif.so.1"
run() {
    local pkg=$1
    shift
    LD_LIBRARY_PATH="$tmp/$pkg${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" LD_BIND_NOW=1 timeout 30 "$@"
}
export LIBHEIF_PLUGIN_PATH="$tmp/aom-plugins"
run rust "$tmp/select" dav1d "$tree/examples/example.avif" | grep -Fx 'dav1d 800x533 fa6ee36f0fba9dfd'
status=0
run rust "$tmp/select" aom "$tree/examples/example.avif" || status=$?
test "$status" = 2
run automatic "$tmp/select" aom "$tree/examples/example.avif" | grep -Fx 'aom 800x533 fa6ee36f0fba9dfd'
{
    echo 'discovery,rounds,workers,init,cleanup,sessions'
    for mode in rust automatic; do
        discovery=0
        if [[ $mode == automatic ]]; then discovery=1; fi
        run "$mode" "$tmp/test" "$tmp/$mode/libheif.so.1" "$discovery" \
            "$a" "$b" "$b/../path a" "$a/../path b" "$a/a.so" "$b/b.so" "$a::$b:"
    done
} > "$work/p193-plugins.csv"
cat "$work/p193-plugins.csv"
