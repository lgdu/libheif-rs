#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay every .avif from the two frozen AOMedia repositories, including negative tests."""
import argparse
import collections
import csv
import hashlib
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from urllib.parse import quote

import numpy as np

from run import DEFAULT, check, digest, write

MANIFEST = Path(__file__).with_name('official.json')
REFERENCE = MANIFEST.resolve().parents[2]/'docs/avif-official.csv'
WIDE_REFERENCE = REFERENCE.with_name('avif-alpha-precision.csv')
SELECTION_REFERENCE = REFERENCE.with_name('avif-selection.csv')


def samples(data, download):
    for repo, group in json.loads(MANIFEST.read_text()).items():
        check(repo in ('av1-avif','libavif'), 'unexpected repository')
        prefix = 'https://raw.githubusercontent.com/AOMediaCodec/'+repo+'/'+group['rev']+'/'
        for name, sha in group['samples'].items():
            check(not Path(name).is_absolute() and '..' not in Path(name).parts and
                  name.endswith('.avif'), 'unexpected filename')
            path = data/repo/name
            if download and not path.exists():
                path.parent.mkdir(parents=True,exist_ok=True)
                with TemporaryDirectory(dir=path.parent) as tmp:
                    src = Path(tmp)/'input'
                    subprocess.run(['curl','--proto','=https','--proto-redir','=https',
                                    '-fsSL','--max-time','90','--retry','3','--max-filesize',
                                    '33554432',prefix+quote(name),'-o',src],check=True)
                    check(digest(src)==sha, 'download checksum mismatch')
                    src.replace(path)
            check(digest(path)==sha, 'checksum mismatch for '+name)
            yield repo, name, path


def invoke(cmd, path):
    with path.open('rb') as src:
        p = subprocess.run(cmd,stdin=src,capture_output=True,timeout=90)
    check(p.returncode in (0, 1),
          f'worker exited with status {p.returncode} at {path.name}')
    check(not any(message in p.stderr for message in
                  (b'missing dav1d decoder', b'expected libheif 1.23.7')),
          'incorrect reference installation')
    return p


def primary_pixels(payload, compat):
    shape, data = payload.split(b'\n',1)
    fields = shape.split()
    alpha_bits = ''
    if compat:
        check(len(fields)==5 and fields[3]==b'4' and fields[4] in (b'8',b'10',b'12'),
              'missing coded alpha depth, rebuild official-rust')
        alpha_bits = fields.pop().decode('ascii')
    w,h,d,c = map(int, fields)
    check(d in (8,10,12) and c in (3,4) and w>0 and h>0 and
          len(data)==w*h*c*(1 if d==8 else 2), 'unexpected native pixel layout')
    return (w,h,d,c), data, alpha_bits


def read(program, path, mode, *, compat=False):
    cmd = [program] if mode=='primary' else [program,'1',mode]
    if compat:
        check(mode == 'primary', 'alpha policy only applies to primary RGBA')
        cmd.append('--libheif')
    p = invoke(cmd, path)
    if p.returncode:
        # Unsupported inputs include sequences and intentionally invalid test files.
        return 'rejected', '', p.stderr.decode('utf-8', 'replace').strip().split('\n')[-1][:160], ''
    data = p.stdout
    alpha_bits = ''
    if mode=='primary':
        (w,h,d,c), data, alpha_bits = primary_pixels(data, compat)
        shape = f'{w}x{h}/{d}/{c}'
    elif mode=='map':
        w,h,_ = p.stderr.split()
        shape = f'{int(w)}x{int(h)}'
    else:
        shape = str(len(data))
    check(data, 'empty pixels')
    return shape, hashlib.sha256(data).hexdigest(), '', alpha_bits


def compare_wide_alpha(source, original, default, compat):
    """Require exact RGB and both independent mappings from the original Alpha8."""
    check(np.array_equal(compat, original), 'RGBA10 compatibility mismatch')
    check(np.array_equal(default[:,:,:3], original[:,:,:3]), 'RGBA10 RGB mismatch')
    a = source[:,:,3].astype(np.uint32)
    check(np.array_equal(original[:,:,3], (a << 2) | (a >> 6)), 'unexpected libheif Alpha10')
    check(np.array_equal(default[:,:,3], (a * 1023 + 127) // 255), 'incorrect rounded Alpha10')
    delta = np.abs(default[:,:,3].astype(np.int32) - original[:,:,3])
    return int(np.count_nonzero(delta)), int(delta.max())


def wide_alpha(work, path, row):
    """Supplement native RGBA8 comparisons without changing their acceptance rules."""
    w,h = map(int, row['original'].split('/')[0].split('x'))
    def pixels(worker, *flags):
        p = invoke([work/'bin'/('official-'+worker), *flags], path)
        check(p.returncode == 0, f'failed wide alpha decode for {path.name} {worker} {flags}')
        shape, data, _ = primary_pixels(p.stdout, '--libheif' in flags)
        depth = 10 if '--wide-rgba' in flags else 8
        check(shape == (w,h,depth,4), f'wrong layout for {path.name}')
        return np.frombuffer(data, dtype='<u2' if depth==10 else 'u1').reshape(h,w,4)
    changed, maximum = compare_wide_alpha(
        pixels('original'), pixels('original','--wide-rgba'),
        pixels('rust','--wide-rgba'), pixels('rust','--wide-rgba','--libheif'))
    return dict(repository=row['repository'],path=row['path'],pixels=w*h,
                compat_equal=True,rgb_equal=True,formula_equal=True,
                alpha_diff_pixels=changed,alpha_max_delta=maximum)


def classify(a, d):
    if not a[1] or not d[1]:
        return 'only-rust' if d[1] else 'only-original' if a[1] else 'rejected-both'
    if a[0]!=d[0]:
        return 'different-layout'
    return 'same' if a[1]==d[1] else 'different-pixels'


def check_regression(rows, expected):
    """Keep the expected layout and rejection class stable across the full sweep."""
    def index(data):
        result = {}
        for row in data:
            key = row['repository'], row['path'], row['mode']
            check(key not in result, f'duplicate check for {key}')
            result[key] = (row['result'], row['original'], row['rust'],
                           row['alpha_bits'], row['compat_rust'], row['compat_result'])
        return result

    actual, baseline = index(rows), index(expected)
    check(actual.keys() == baseline.keys(), 'official test inventory changed')
    changes = [key for key in actual if actual[key] != baseline[key]]
    check(not changes, f'{len(changes)} result or layout changes, first cases {changes[:5]}')


def check_extra_primaries(rows, work, data):
    """Without libheif pixels, require the native YUV digest from the independent replay."""
    with SELECTION_REFERENCE.open(newline='') as source:
        expected = {(r['repository'], r['path']): r for r in csv.DictReader(source)
                    if r['entry'] == 'primary'}
    extra = {(r['repository'], r['path']) for r in rows
             if r['mode'] == 'primary' and r['result'] == 'only-rust'}
    check(extra == expected.keys(), 'extra primary inventory changed')
    for (repo, name), row in expected.items():
        for threads in ('1', '4'):
            p = invoke([work/'bin'/'official-rust', '--yuv', 'primary', threads], data/repo/name)
            check(p.returncode == 0, f'failed to read native planes: {name}')
            header, pixels = p.stdout.split(b'\n', 1)
            check(header.decode().split() == [row['width'], row['height'], row['bits'], '1']
                  and row['sampling'] == '420'
                  and hashlib.sha256(pixels).hexdigest() == row['yuv_sha256'],
                  f'changed YUV layout or pixels: {name}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data',type=Path,required=True)
    parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--wide-alpha-output',type=Path,
                        help='also verify both RGBA10 policies on 8-bit RGBA inputs')
    parser.add_argument('--work',type=Path,default=DEFAULT)
    parser.add_argument('--download',action='store_true')
    parser.add_argument('--check',action='store_true',
                        help='fail on changes from docs/avif-official.csv')
    args = parser.parse_args()
    os.umask(0o077)
    outputs = [p.resolve() for p in (args.output, args.wide_alpha_output) if p]
    check(len(set(outputs)) == len(outputs), 'choose separate CSV files')
    if args.check:
        check(not set(outputs).intersection([REFERENCE.resolve(), WIDE_REFERENCE.resolve(),
                                             SELECTION_REFERENCE.resolve()]),
              'choose a separate output file')
        with REFERENCE.open(newline='') as f:
            expected = list(csv.DictReader(f))
    rows = []
    for repo, name, path in samples(args.data,args.download):
        # Only a candidate filter. Both implementations resolve the actual graph.
        modes = ['primary']
        if b'tmap' in path.read_bytes():
            modes.extend(['map','display-hdr'])
        for mode in modes:
            prefix = 'official-' if mode=='primary' else 'decode-'
            a,d = [read(args.work/'bin'/(prefix+k),path,mode) for k in ('original','rust')]
            # Only interleaved RGBA primaries use the policy. Run a second
            # process so each mode is independently compared with libheif.
            alpha_bits = compat_rust = compat_result = ''
            if mode=='primary' and (a[0].endswith('/4') or d[0].endswith('/4')):
                compat = read(args.work/'bin'/'official-rust',path,mode,compat=True)
                alpha_bits, compat_rust, compat_result = compat[3], compat[0], classify(a,compat)
            rows.append(dict(repository=repo,path=name,mode=mode,original=a[0],
                             rust=d[0],result=classify(a,d),rust_error=d[2],
                             original_error=a[2],alpha_bits=alpha_bits,
                             compat_rust=compat_rust,compat_result=compat_result))
    write(args.output,rows)
    for key, count in sorted(collections.Counter((x['repository'],x['mode'],x['result'])
                                                  for x in rows).items()):
        print(*key,count)
    for key, count in sorted(collections.Counter(
            (x['compat_rust'].split('/')[1],x['alpha_bits'],x['compat_result'])
            for x in rows if x['alpha_bits']).items()):
        print('RGBA libheif (color bits, alpha bits, result, count)', *key, count)
    if args.check:
        check_regression(rows, expected)
        check_extra_primaries(rows, args.work, args.data)
    if args.wide_alpha_output:
        wide = [wide_alpha(args.work, args.data/r['repository']/r['path'], r)
                for r in rows if r['alpha_bits']=='8' and r['original'].endswith('/8/4')]
        check(wide, 'missing 8-bit RGBA inputs')
        write(args.wide_alpha_output, wide)
        print('RGBA10 from RGBA8', len(wide), 'matched libheif compatibility and rounded alpha,',
              sum(x['alpha_diff_pixels'] for x in wide), 'alpha samples differ between modes')
        if args.check:
            with WIDE_REFERENCE.open(newline='') as a, args.wide_alpha_output.open(newline='') as b:
                check(list(csv.DictReader(a)) == list(csv.DictReader(b)), 'RGBA10 results changed')


if __name__=='__main__':
    main()
