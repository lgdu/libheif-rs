#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Exercise an external codec, its sibling dependency and explicit decoder IDs.
set -euo pipefail
tree="${1:?upstream source}"
inc="${2:?include directory}"
library="${3:?absolute library path}"
root="${4:?work directory}"
mkdir -p "$root"
tmp=$(mktemp -d "$root/modules.XXXXXXXX")
dir="$tmp/codec directory"
mkdir "$dir"
libdir=$(dirname "$library")
cc=${CC:-cc}
common=(-std=c11 -Wall -Wextra -Werror -I"$inc")
link=("$library")
fixture=benchmarks/c-api/p171_fixture.c
case $(uname -s) in
  Darwin)
    ext=dylib
    export DYLD_LIBRARY_PATH="$libdir"
    link+=("-Wl,-rpath,$libdir")
    "$cc" -DBUILD_HELPER -dynamiclib "$fixture" -Wl,-install_name,@loader_path/libp171helper.dylib -o "$dir/helper"
    "$cc" "${common[@]}" -dynamiclib "$fixture" "$dir/helper" -o "$dir/fixture.$ext"
    ;;
  MINGW*|MSYS*)
    ext=dll
    export PATH="$libdir:$PATH"
    "$cc" -DBUILD_HELPER -shared "$fixture" -o "$dir/libp171helper.dll" "-Wl,--out-implib,$tmp/import.a"
    "$cc" "${common[@]}" -shared "$fixture" "$tmp/import.a" -o "$dir/fixture.dll"
    mv "$dir/libp171helper.dll" "$dir/helper"
    ;;
  Linux)
    ext=so
    export LD_LIBRARY_PATH="$libdir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    "$cc" -DBUILD_HELPER -fPIC -shared "$fixture" -Wl,-soname,libp171helper.so -o "$dir/helper"
    "$cc" "${common[@]}" -fPIC -shared "$fixture" "$dir/helper" -Wl,-rpath,'$ORIGIN' -o "$dir/fixture.so"
    ;;
  *) exit 2 ;;
esac
"$cc" "${common[@]}" benchmarks/c-api/p171_plugins.c "${link[@]}" -o "$tmp/plugin-test"
"$cc" "${common[@]}" benchmarks/c-api/p171_select.c "${link[@]}" -o "$tmp/select-decoder"
"$tmp/plugin-test" "$dir/fixture.$ext" "$dir/helper" "$dir/libp171helper.$ext" "$tree/examples/example.avif"
"$tmp/select-decoder"
"$tmp/select-decoder" libde265 "$tree/examples/example.heic" | tr -d '\r' | grep -Fx 'libde265 1280x854 9563ad71245621e0'
"$tmp/select-decoder" dav1d "$tree/examples/example.avif" | tr -d '\r' | grep -Fx 'dav1d 800x533 fa6ee36f0fba9dfd'
# An unavailable or mismatched backend must not silently switch to a default.
status=0
"$tmp/select-decoder" absent "$tree/examples/example.avif" || status=$?
test "$status" = 2
status=0
"$tmp/select-decoder" dav1d "$tree/examples/example.heic" || status=$?
test "$status" = 1

module=(-shared)
case "$ext" in
  dylib) module=(-dynamiclib) ;;
  so) module+=(-fPIC) ;;
esac
for key in a b; do
  mkdir "$tmp/path $key"
  "$cc" "${common[@]}" "${module[@]}" "-DFIXTURE_ID=\"paths-$key\"" "$fixture" -o "$tmp/path $key/module-$key.$ext"
done
"$cc" "${common[@]}" benchmarks/c-api/p183_paths.c "${link[@]}" -o "$tmp/path-test"
"$tmp/path-test" "$tmp/path a" "$tmp/path b/../path a" "$tmp/path b" "$tmp/path a/module-a.$ext"
