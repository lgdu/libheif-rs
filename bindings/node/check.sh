#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/../.."
src=$(realpath "${LIBHEIF_SOURCE:-target/libheif-bench/libheif-1.23.7}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath -m "${C_API_WORK:-target/c-api}")
dir="$work/node-tests"
python3 bindings/node/build.py "$dir" "$prefix" "$src"
mkdir -p "$dir/scripts"
cp "$src/scripts/test-javascript.js" "$dir/scripts/"
cp bindings/node/test.js "$dir/"
ln -sfn "$src/examples" "$dir/examples"
cd "$dir"
for codec in 1 4;do
    LD_LIBRARY_PATH="$prefix/lib:${LD_LIBRARY_PATH:-}" "$work/annotations" "$prefix/lib/libheif.so.1" write "$codec.heif" "$codec" note
done
for lib in "$prefix/lib" "$work/rust";do
    export LD_LIBRARY_PATH="$lib:${LD_LIBRARY_PATH:-}" LD_BIND_NOW=1
    node scripts/test-javascript.js
    node test.js 1.heif 4.heif | LC_ALL=C sort >"$(basename "$lib").log"
done
diff -u lib.log rust.log
cat rust.log
