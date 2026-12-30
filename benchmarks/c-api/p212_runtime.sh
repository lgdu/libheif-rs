#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
set -euo pipefail
prefix=$(realpath "${1:-target/libheif-bench/install}")
rust=$(realpath -s "${2:-target/c-api/rust/libheif.so.1}")
work=${3:-target/c-api}
data="${4:-target/libheif-bench/libheif-1.23.7}/tests/data"
oracle="$prefix/lib/libheif.so.1"
mkdir -p "$work"
client="$work/p212-runtime"
[[ ! "$oracle" -ef "$rust" ]]
unset LIBHEIF_PLUGIN_PATH LIBHEIF_SECURITY_LIMITS
"${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Werror -I"$prefix/include" benchmarks/c-api/p212_runtime.c \
    -L"$prefix/lib" -lheif -ldl -pthread -o "$client"
run() {
    local provider=$1
    LD_LIBRARY_PATH="$(dirname "$provider"):${LD_LIBRARY_PATH:-}" "$client" "$@"
}
avif="$work/p212-repeat.avif"
heic="$work/p212-repeat.heic"
run "$rust" 1 context "$data/with-alpha-512x512.heic" "$data/clap_cropped_irot_imir.avif" "$avif" "$heic" >/dev/null
# The writer emits a single dimg with 12 independent tile IDs. Reuse the
# first colour/alpha pair in the second position without moving payloads.
python3 - "$avif" "$heic" <<'PYTHON'
from pathlib import Path
import struct, sys

for path in map(Path, sys.argv[1:]):
    data = bytearray(path.read_bytes())
    pos = data.index(b"dimg")
    assert struct.unpack_from(">I4sHH", data, pos - 4) == (36, b"dimg", 1, 12)
    assert data[pos + 8:pos + 12] == bytes.fromhex("00020004")
    data[pos + 10:pos + 12] = data[pos + 8:pos + 10]
    path.write_bytes(data)
PYTHON
for version in 0 1; do
    lib=$oracle
    if (( version )); then lib=$rust; fi
    {
        echo 'test,code,subcode,starts,ends,allocations,releases,borrowed_rgba8,rgba8'
        run "$lib" "$version" context "$data/with-alpha-512x512.heic" "$data/clap_cropped_irot_imir.avif"
        run "$lib" "$version" grid "$avif" avif
        run "$lib" "$version" grid "$heic" heic
        for priority in 60 61; do
            for reverse in 0 1; do
                run "$lib" "$version" plugins "$priority" "$reverse"
            done
        done
    } > "$work/p212-runtime-$version.csv"
done
diff -u "$work/p212-runtime-0.csv" "$work/p212-runtime-1.csv"
cp "$work/p212-runtime-1.csv" "$work/p212-runtime.csv"
cat "$work/p212-runtime.csv"
