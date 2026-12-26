#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run after check.sh with the same C_API_WORK and LIBHEIF_PREFIX.
set -euo pipefail
cd "$(dirname "$0")/../.."
export LC_ALL=C
prefix=$(realpath "${LIBHEIF_PREFIX:-target/libheif-bench/install}")
work=$(realpath "${C_API_WORK:-target/c-api}")
rust="$work/rust/libheif.so.1"
heic=target/heic-public/data
avif=target/avif-iso/official
check=0
while (( $# )); do
    case "$1" in
        --check) check=1; shift ;;
        --rust) rust=$2; shift 2 ;;
        --heic) heic=$2; shift 2 ;;
        --avif) avif=$2; shift 2 ;;
        *) echo "usage: $0 [--check] [--rust path/to/libheif.so.1] [--heic dir] [--avif dir]" >&2; exit 2 ;;
    esac
done
if [[ ! -x $work/options || $work/options -ot benchmarks/c-api/options.c ]]; then
    echo "Run benchmarks/c-api/check.sh to build the C clients first." >&2
    exit 1
fi
if [[ $rust -ef $prefix/lib/libheif.so.1 || $work -ef docs ]]; then
    echo "Use separate directories for the two providers and generated results." >&2
    exit 1
fi

# Reuse the corpus manifests for the six listed inputs. The transformed
# AVIF fixture is also distributed in the pinned libheif release.
python3 - "$prefix/lib/libheif.so.1" "$rust" "$work" "$heic" "$avif" <<'PY'
import csv
from hashlib import sha256
import os
from pathlib import Path
from types import SimpleNamespace
import subprocess
import sys

sys.path.insert(0, 'benchmarks/c-api')
from compare import LIB, cases, require

reference, rust, work, heic, avif = map(Path, sys.argv[1:])
manifest = {(source, name): (path, digest)
            for _, source, name, path, digest in cases(SimpleNamespace(heic=heic, avif=avif))}
fixtures = {
    'heic': manifest['libheif', 'tests/data/clap_cropped.heic'],
    'avif': (LIB / 'libheif-1.23.7/tests/data/clap_cropped_irot_imir.avif',
             '15d854779bb939ee34e887ad69ab57c8837b74ffe2e394e4f40453dc04bbbf9d'),
    'alpha': manifest['libheif', 'tests/data/with-alpha-512x512.heic'],
    'grid': manifest['imazen', 'testdata/features/grid.heic'],
    'grid-sofa': manifest['libavif', 'tests/data/sofa_grid1x5_420.avif'],
    'grid-alpha': manifest['libavif', 'tests/data/color_grid_alpha_grid_shared_tiles.avif'],
    'grid-gain': manifest['libavif', 'tests/data/color_grid_alpha_grid_gainmap_nogrid.avif'],
}
for path, digest in fixtures.values():
    require(sha256(path.read_bytes()).hexdigest() == digest, f'fixture digest {path}')
for lib, name in ((reference, 'reference-options.csv'), (rust, 'c-options.csv')):
    lib = lib.absolute()
    require(lib.is_file(), str(lib))
    env = dict(os.environ, LD_BIND_NOW='1', HEIF_OPTIONS_PROVIDER=str(lib))
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (str(lib.parent), env.get('LD_LIBRARY_PATH'))))
    rows = []
    for fixture, (path, _) in fixtures.items():
        data = subprocess.check_output([work / 'options', fixture, path], env=env, text=True, timeout=120)
        records = list(csv.reader(data.splitlines()))
        require(records and all(len(r) == 14 and r[0] == fixture for r in records), fixture)
        rows.extend(records)
    with (work / name).open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow('fixture option code subcode width height bits fnv64 starts max progress last ends cancels'.split())
        writer.writerows(rows)
PY
diff -u "$work/reference-options.csv" "$work/c-options.csv"
if (( check )); then
    diff -u docs/c-options.csv "$work/c-options.csv"
fi
echo "Option and Grid callback comparisons passed: $work/c-options.csv"
