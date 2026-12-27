#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after native.sh optional, with WITH_UNCOMPRESSED_CODEC=ON on the oracle.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(realpath "${C_API_WORK:-target/c-api}")
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
data="$PWD/target/libheif-bench/libheif-1.23.7/tests/data"
oracle=$(realpath -s "${LIBHEIF_EXTRA:-$work/extra/libheif/libheif.so.1}")
rust="$work/rust/libheif.so.1"
tmp=$(mktemp -d "$work/check-limits.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
unset HEIF_TEST_INTRA LIBHEIF_SECURITY_LIMITS
"${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Werror -I"$prefix/include" \
    benchmarks/c-api/p134_limits.c -L"$prefix/lib" -lheif -ldl -o "$work/p134-limits"
LD_LIBRARY_PATH="$(dirname "$oracle"):${LD_LIBRARY_PATH:-}" \
    "$work/sequence" "$oracle" write "$tmp/movie.avif" 4
cd "$tmp"
cp "$data/uncompressed_comp_RGB_tiled.heif" rgb.heif
cp "$data/uncompressed_pix_R8G8B8_bsz0_psz5_tiled.heif" pixel.heif
python3 - <<'PY'
from pathlib import Path
from struct import pack, pack_into, unpack_from


def box(kind, payload):
    return pack('>I4s', 8 + len(payload), kind) + payload


# Add sensor properties without changing item offsets. Keep the original
# media bytes in place and move the extended metadata behind the mdat.
data = bytearray(Path('rgb.heif').read_bytes())
start = data.index(b'meta') - 4
size, = unpack_from('>I', data, start)
meta = data[start:start+size]
data[start+4:start+8] = b'free'


def fixture(name, extra):
    extended = bytearray(meta)
    for kind in [b'meta', b'iprp', b'ipco']:
        pos = extended.index(kind) - 4
        length, = unpack_from('>I', extended, pos)
        pack_into('>I', extended, pos, length + len(extra))
    extended[pos+length:pos+length] = extra
    Path(name + '.heif').write_bytes(data + extended)


fixture('cpat', box(b'cpat', pack('>IHH', 0, 2, 2) + 4 * pack('>If', 0, 1.0)))
fixture('splz', box(b'splz', pack('>IIIHH', 0, 1, 0, 2, 2) + 4 * pack('>f', 0.0)))
fixture('sbpm', box(b'sbpm', pack('>IIIBIII', 0, 1, 0, 0, 1, 1, 1) + pack('>IIII', 2, 3, 4, 5)))
snuc = box(b'snuc', pack('>IIIBII', 0, 1, 0, 0, 2, 2) + 8 * pack('>f', 1.0))
fixture('snuc', snuc)
fixture('pair', 2 * snuc)

# Reorder complete sibling boxes, leaving all media offsets untouched.
# stsc reports 2/0 when its samples-per-chunk field exceeds the frame
# budget. It must precede stts to exercise that distinct upstream error.
movie = bytearray(Path('movie.avif').read_bytes())
i = movie.index(b'stts') - 4
j = movie.index(b'stsc') - 4
end = j + unpack_from('>I', movie, j)[0]
assert i < j < end
movie[i:end] = movie[j:end] + movie[i:j]
Path('stsc-first.avif').write_bytes(movie)
PY
run() {
    LD_LIBRARY_PATH="$(dirname "$1"):${LD_LIBRARY_PATH:-}" "$work/p134-limits" "$1"
}
run "$oracle" > reference.csv
run "$rust" > rust.csv
diff -u reference.csv rust.csv
cp rust.csv "$work/p134-limits.csv"
echo "P13.4 limits $(($(wc -l < rust.csv)-1)) exact"
