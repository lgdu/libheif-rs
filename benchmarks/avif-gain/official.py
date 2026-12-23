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

from run import DEFAULT, check, digest, write

MANIFEST = Path(__file__).with_name('official.json')
REFERENCE = MANIFEST.resolve().parents[2]/'docs/avif-official.csv'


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


def read(program, path, mode):
    cmd = [program] if mode=='primary' else [program,'1',mode]
    with path.open('rb') as src:
        p = subprocess.run(cmd,stdin=src,capture_output=True,timeout=90)
    check(p.returncode in (0, 1),
          f'worker exited with status {p.returncode} at {path.name}')
    check(not any(message in p.stderr for message in
                  (b'missing dav1d decoder', b'expected libheif 1.23.7')),
          'incorrect reference installation')
    if p.returncode:
        # Unsupported inputs include sequences and intentionally invalid test files.
        return 'rejected', '', p.stderr.decode('utf-8', 'replace').strip().split('\n')[-1][:160]
    data = p.stdout
    if mode=='primary':
        shape, data = data.split(b'\n',1)
        w,h,d,c = map(int, shape.split())
        check(d in (8,10,12) and c in (3,4) and w*h>0 and
              len(data)==w*h*c*(1 if d==8 else 2), 'unexpected native pixel layout')
        shape = f'{w}x{h}/{d}/{c}'
    elif mode=='map':
        w,h,_ = p.stderr.split()
        shape = f'{int(w)}x{int(h)}'
    else:
        shape = str(len(data))
    check(data, 'empty pixels')
    return shape, hashlib.sha256(data).hexdigest(), ''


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
            result[key] = row['result'], row['original'], row['rust']
        return result

    actual, baseline = index(rows), index(expected)
    check(actual.keys() == baseline.keys(), 'official test inventory changed')
    changes = [key for key in actual if actual[key] != baseline[key]]
    check(not changes, f'{len(changes)} result or layout changes, first cases {changes[:5]}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data',type=Path,required=True)
    parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--work',type=Path,default=DEFAULT)
    parser.add_argument('--download',action='store_true')
    parser.add_argument('--check',action='store_true',
                        help='fail on changes from docs/avif-official.csv')
    args = parser.parse_args()
    os.umask(0o077)
    if args.check:
        check(args.output.resolve() != REFERENCE.resolve(), 'choose a separate output file')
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
            rows.append(dict(repository=repo,path=name,mode=mode,original=a[0],
                             rust=d[0],result=classify(a,d),rust_error=d[2],
                             original_error=a[2]))
    write(args.output,rows)
    for key, count in sorted(collections.Counter((x['repository'],x['mode'],x['result'])
                                                  for x in rows).items()):
        print(*key,count)
    if args.check:
        check_regression(rows, expected)


if __name__=='__main__':
    main()
