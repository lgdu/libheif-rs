#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read full and random-access Grid outputs. No media leaves the work directory."""
import argparse
import csv
from hashlib import sha256
from itertools import product
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / 'target/alpha-oracle'
ORIGINAL = WORK / 'bin/grid-original'
RUST = WORK / 'debug/grid-check'


def source(alpha):
    pixels = bytearray()
    for y, x in product(range(117), range(239)):
        a = (5*x + 7*y) & 255
        for c in (x + 37*y, x*7 + y, x*11 + y*13):
            c &= 255
            pixels.append((c*a + 127)//255 if alpha == 'prem' else c)
        if alpha != 'rgb':
            pixels.append(a)
    return bytes(pixels)


def run(folder, cmd):
    env = os.environ.copy()
    lib = ROOT / 'target/libheif-bench/install/lib'
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (str(lib), env.get('LD_LIBRARY_PATH'))))
    ret = subprocess.run(cmd, capture_output=True, cwd=folder, env=env, timeout=120)
    if ret.returncode:
        raise RuntimeError(f'{cmd} failed: {ret.stderr.decode(errors="replace")[:600]}')
    return ret.stdout.split()


def require(ok, field):
    if not ok:
        raise ValueError(field)


def compare(folder, codec, writer, mode, alpha, quality, orientation, transform, depth=8, path=''):
    args = ['read', codec, str(int(transform)), str(depth)]
    ref, rust = (run(folder, [exe, *args]) for exe in (ORIGINAL, RUST))
    require(ref == rust, f'layout, alpha flags and tile IDs: {ref} vs {rust}')
    cols, rows, tw, th, w, h, left, top, has_alpha, prem = map(int, ref[:10])
    require(len(ref) == cols*rows+10, 'incomplete tile IDs')
    require((has_alpha, prem) == (int(alpha != 'rgb'), int(alpha == 'prem')), 'alpha association')
    if writer != 'official':
        require(cols*rows == 6, 'expected 6 independently decodable tiles')
    for y, x in product(range(rows), range(cols)):
        item = f'{x}-{y}'
        require((folder/(item+'.ref')).read_bytes() == (folder/(item+'.rust')).read_bytes(),
                f'tile {item} has different pixels')
    whole = (folder/'full.ref').read_bytes()
    stitched = (folder/'full.rust').read_bytes()
    exact = whole == stitched
    require(len(whole) == len(stitched) == w*h*(3 + has_alpha)*(1 if depth == 8 else 2), 'length')
    if not exact:
        # For odd 4:2:0 images libheif can resample before rotating the
        # whole grid. Its even-sized independent tiles skip that step.
        require(writer == 'libheif' and mode == 'odd' and orientation > 1 and transform,
                'unexpected full-image difference')
    if not has_alpha and depth == 8:
        require((folder/'compat.rust').read_bytes() == whole, 'whole-image compatibility')
    if writer == 'rust':
        pixels = (folder/'pixels').read_bytes()
        if quality == 'lossless':
            require(stitched == pixels, 'lossless pixels')
        if has_alpha:
            require(stitched[3::4] == pixels[3::4], 'lossless alpha')
    return dict(codec=codec, writer=writer, mode=mode, alpha=alpha, quality=quality,
                orientation=orientation, transform=int(transform), depth=depth, columns=cols, rows=rows,
                tile_width=tw, tile_height=th, width=w, height=h, left_offset=left, top_offset=top,
                tiles=cols*rows, layout_and_ids_equal=True, tile_pixels_equal=True,
                stitched_equals_full_ref=exact, compat_full_equal=True if not has_alpha and depth == 8 else '',
                path=path)


def synthetic():
    for codec in ('heic', 'avif'):
        for mode, angle in [('batch', 0), *product(('odd', 'even'), range(1, 9))]:
            with TemporaryDirectory() as tmp:
                folder = Path(tmp)
                run(folder, [ORIGINAL, 'write', codec, str(angle), mode])
                for transform in (False, True):
                    yield compare(folder, codec, 'libheif', mode, 'rgb', 'q80', angle, transform)
        for alpha, quality in product(('rgb', 'straight', 'prem'), ('q80', 'lossless')):
            with TemporaryDirectory() as tmp:
                folder = Path(tmp)
                (folder/'pixels').write_bytes(source(alpha))
                for mode in ('serial', 'parallel', 'incremental'):
                    run(folder, [RUST, 'write', codec, alpha, quality, mode])
                    row = compare(folder, codec, 'rust', mode, alpha, quality, 1, True)
                    pixels = (folder/'full.rust').read_bytes()
                    if mode == 'serial':
                        first = pixels
                    else:
                        require(first == pixels, 'tile submission order changes pixels')
                    yield row


def official(data):
    with (ROOT/'docs/avif-official.csv').open(newline='') as f:
        manifest = [r for r in csv.DictReader(f) if r['mode'] == 'primary' and r['result'] == 'same']
    hashes = json.loads((ROOT/'benchmarks/avif-gain/official.json').read_text())
    for row in manifest:
        repo, name = row['repository'], row['path']
        src = data/repo/name
        require(sha256(src.read_bytes()).hexdigest() == hashes[repo]['samples'][name], 'input hash')
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder/'grid.heif').symlink_to(src.resolve())
            if run(folder, [RUST, 'probe', 'avif']) != [b'true']:
                continue
            depth = int(row['rust'].split('/')[1])
            yield compare(folder, 'avif', 'official', repo, 'straight' if row['alpha_bits'] else 'rgb',
                          '', '', True, depth, name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, help='Instead of generated cases, read the local official AVIF corpus')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    rows = list(official(args.data) if args.data else synthetic())
    require(len(rows) > 0 if args.data else len(rows) == 104, 'missing comparisons')
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open('w', newline='') as f:
        out = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator='\n')
        out.writeheader()
        out.writerows(rows)
    print(f"{len(rows)} layouts, {sum(r['tiles'] for r in rows)} matching tiles, "
          f"{sum(not r['stitched_equals_full_ref'] for r in rows)} resampled full images")


if __name__ == '__main__':
    main()
