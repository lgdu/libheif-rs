#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare four ISO PQ+alpha fixtures to native libavif and independent linear math.

Use --archive for offline testing with the same pinned upstream source as
check-libavif.py. Supply --data to use the official.py sample cache instead of
the identical fixtures inside the tarball. Differences count channel values,
including fully transparent ones. Output units are integer codes.

The gain8 and nearest8 columns compare native and nearest chroma sampling.
raw16 compares the two APIs directly. sdr_white16 brings the Rust output
to libavif's clipping range. libavif_replay16 replays the libavif inputs after
YUV scaling. formula16 independently reconstructs the Rust RGB gain input.
compat16 and compat_alpha16 compare the optional YUV-first renderer to
native RGBA16 directly. alpha16 compares default coverage to integer-normalized
10-bit input. The reader also tests all 10-bit premultiplied grey/alpha pairs,
zero-alpha pixels with and without gain offsets, and alpha rounding.
"""
import argparse
import json
import os
from pathlib import Path
import runpy
import shlex
import subprocess
from tempfile import TemporaryDirectory

import numpy as np

from run import DEFAULT, check, digest, write

HERE = Path(__file__).resolve().parent
CASES = (
    'color_grid_alpha_grid_gainmap_nogrid',
    'color_grid_gainmap_different_grid',
    'color_nogrid_alpha_nogrid_gainmap_grid',
    'unsupported_gainmap_writer_version_with_extra_bytes',
)


def build(tmp, archive, rev):
    # Reuse the pinned build, including archive verification and dav1d checks.
    shared = runpy.run_path(str(HERE/'check-libavif.py'))
    source, _ = shared['build'](tmp, archive, rev, strict_fp=True)
    reader = tmp/'alpha-libavif'
    subprocess.run(['cc', '-std=c11', '-O2', '-Wall', '-Wextra', '-I', source/'include',
                    HERE/'alpha-libavif.c', tmp/'build/libavif.a',
                    *shlex.split(shared['pkg']('--libs')), '-lm', '-pthread', '-o', reader],
                   check=True)
    subprocess.run([reader, '--check-prem'], check=True, timeout=60)
    return source, reader


def native(reader, path):
    header, data = subprocess.check_output([reader, path], timeout=60).split(b'\n', 1)
    tokens = header.split()
    w, h, gw, gh = map(int, tokens[:4])
    params = list(map(float, tokens[4:]))
    check(len(params) == 21 and params[:2] == [3, 0] and params[-4:] == [1, 2, 16, 10],
          'unexpected reference metadata')
    n, m = w*h, gw*gh
    check(len(data) == 19*n + 6*m and min(w, h, gw, gh) > 0, 'native layout')
    base = np.frombuffer(data, np.uint16, 4*n).reshape(h, w, 4)
    gain = np.frombuffer(data, np.uint8, 3*m, 8*n).reshape(gh, gw, 3)
    nearest = np.frombuffer(data, np.uint8, 3*m, 8*n + 3*m).reshape(gh, gw, 3)
    rgba16 = np.frombuffer(data, np.uint16, 4*n, 8*n + 6*m).reshape(h, w, 4)
    scaled = np.frombuffer(data, np.uint8, 3*n, 16*n + 6*m).reshape(h, w, 3)
    check(base.max() <= 1023, 'invalid 10-bit input')
    return params, base, gain, nearest, rgba16, scaled


def reconstruct(base, gain, params, full_scale=2):
    """ST 2084 with 203 cd/m² SDR white. Full scale denotes multiples of SDR white."""
    def resize(x, out, axis):
        n = x.shape[axis]
        pos = np.clip((np.arange(out) + .5)*n/out - .5, 0, n - 1)
        left = pos.astype(np.int64)
        frac = (pos - left).reshape((-1, 1, 1) if axis == 0 else (1, -1, 1))
        return x.take(left, axis=axis)*(1-frac) + x.take(np.minimum(left+1, n-1), axis=axis)*frac

    h, w, _ = base.shape
    u = resize(resize(gain/255., w, 1), h, 0)
    p = (base/1023.)**(32/2523)
    light = (np.maximum(0, p - 3424/4096)/(2413/128 - (2392/128)*p))**(16384/2610)
    light *= 10000/203
    lo, hi, gamma, base_off, alt_off = np.array(params[2:17]).reshape(3, 5).T
    weight = (1 - params[0])/abs(params[1] - params[0])
    linear = (light + base_off)*np.exp2(weight*(lo + (hi-lo)*u**(1/gamma))) - alt_off
    # For these files CICP primaries 2 resolve to BT.709 in libavif.
    matrix = np.array([[.6274038959, .3292830384, .0433130657],
                       [.0690972894, .9195403951, .0113623156],
                       [.0163914389, .0880133079, .8955952532]])
    return np.floor(np.clip(linear @ matrix.T * (65535/full_scale), 0, 65535) + .5).astype('<u2')


def compare(row, tag, ref, actual):
    check(ref.shape == actual.shape, f'{tag} size')
    err = np.abs(np.subtract(ref, actual, dtype=np.int32))
    row[tag+'_diff'] = int(np.count_nonzero(err))
    row[tag+'_mae'] = float(np.mean(err))
    row[tag+'_max'] = int(np.max(err))


def exercise(reader, folder, worker, threads, files):
    rows = []
    for name in CASES:
        rel = 'tests/data/'+name+'.avif'
        path = folder/rel
        check(digest(path) == files[rel], 'sample checksum for '+name)
        params, rgba10, gain, nearest, native_rgba, scaled = native(reader, path)
        native_hdr = native_rgba[..., :3]
        # Replaying the native conversion on the already scaled gain
        # isolates YUV interpolation from PQ decoding and composition.
        replay = reconstruct(rgba10[..., :3], scaled, params, full_scale=1)
        h, w = rgba10.shape[:2]
        gh, gw = gain.shape[:2]
        alpha = (rgba10[..., 3].astype(np.uint32)*65535 + 511)//1023
        check(alpha.min() < alpha.max(), 'fixture must have varying alpha')
        previous = None
        for count in threads:
            values = {}
            for mode in ('meta', 'rgb', 'map', 'display-hdr', 'display-rgba', 'libavif-rgba'):
                with path.open('rb') as src:
                    result = subprocess.run([worker, str(count), mode], stdin=src,
                                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60)
                check(result.returncode == 0, f'{name} {mode} {result.stderr[-256:]!r}')
                values[mode] = result.stdout
                if mode == 'map':
                    check(list(map(float, result.stderr.split())) == [gw, gh, 1],
                          'gain geometry or headroom mismatch')
            check(previous is None or values == previous, 'output changed with thread budget')
            previous = values
            # libavif does not expose the three HEIF item IDs. Match the
            # remaining fields (including both headrooms) by numeric value.
            check(list(map(float, values['meta'].split()[3:])) == params, 'metadata mismatch')
            rgb = np.frombuffer(values['rgb'], '<u2').reshape(h, w, 3)
            samples = np.frombuffer(values['map'], np.uint8).reshape(gh, gw, 3)
            hdr = np.frombuffer(values['display-hdr'], '<u2').reshape(h, w, 3)
            rgba = np.frombuffer(values['display-rgba'], '<u2').reshape(h, w, 4)
            check(rgb.max() <= 1023 and np.array_equal(hdr, rgba[..., :3]), 'RGB output mismatch')
            row = dict(case=path.name, threads=count, width=w, height=h, gain_width=gw, gain_height=gh)
            compat = np.frombuffer(values['libavif-rgba'], '<u2').reshape(h, w, 4)
            compare(row, 'compat16', native_hdr, compat[..., :3])
            compare(row, 'compat_alpha16', native_rgba[..., 3], compat[..., 3])
            compare(row, 'alpha16', alpha, rgba[..., 3])
            compare(row, 'base10', rgba10[..., :3], rgb)
            compare(row, 'gain8', gain, samples)
            compare(row, 'nearest8', nearest, samples)
            # Native libavif linear RGB16 clips at SDR white. Rust represents
            # one stop above SDR at 65535. Preserve both the raw comparison
            # and a separate diagnostic with matching units and clipping.
            compare(row, 'raw16', native_hdr, hdr)
            compare(row, 'sdr_white16', native_hdr, np.minimum(hdr.astype(np.int32)*2, 65535))
            compare(row, 'libavif_replay16', native_hdr, replay)
            compare(row, 'formula16', reconstruct(rgb, samples, params), hdr)
            check(row['compat_alpha16_diff'] == 0, 'libavif profile alpha mismatch')
            check(row['compat16_max'] <= 1, 'libavif profile RGB16 mismatch')
            check(row['alpha16_diff'] == 0, 'alpha differs from native 10-bit samples')
            check(row['formula16_max'] <= 1, 'independent RGB16 reconstruction mismatch')
            rows.append(row)
    return rows


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work', type=Path, default=DEFAULT)
    ap.add_argument('--archive', type=Path)
    ap.add_argument('--data', type=Path)
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--threads', type=int, choices=(1, 2, 4), action='append')
    args = ap.parse_args()
    os.umask(0o077)
    manifest = json.loads((HERE/'official.json').read_text())['libavif']
    with TemporaryDirectory(dir=args.work) as tmp:
        root, tool = build(Path(tmp), args.archive, manifest['rev'])
        directory = args.data/'libavif' if args.data else root
        result = exercise(tool, directory, args.work/'bin/decode-rust',
                          args.threads or [1, 4], manifest['samples'])
        write(args.output, result)
