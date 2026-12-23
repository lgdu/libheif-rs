#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read unmodified public AVIF files and time the fixed sampling plan."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from run import Bench, DEFAULT, WORKERS, check, digest, write

MANIFEST = Path(__file__).with_name('public.json')


def fetch(entry, folder, download):
    url = entry['url']
    parsed = urlparse(url)
    check(parsed.scheme == 'https', 'HTTPS required')
    name = Path(parsed.path).name
    check(name.endswith('.avif'), 'not an AVIF sample')
    dest = folder/name
    if download and not dest.is_file():
        with TemporaryDirectory(dir=folder) as tmp:
            file = Path(tmp)/'sample'
            subprocess.run(['curl', '--proto', '=https', '--proto-redir', '=https',
                            '-fsSL', '--retry', '3', '--max-time', '90', '--max-filesize',
                            '33554432', url, '-o', file], check=True)
            check(digest(file) == entry['sha256'], 'download checksum mismatch')
            file.replace(dest)
    check(digest(dest) == entry['sha256'], 'input checksum mismatch')
    return dest


def verify(bench, file, entry, diagnostics=None):
    w, h = entry['width'], entry['height']
    gw, gh = entry['gain_width'], entry['gain_height']
    hashes = {}
    for mode in ('meta', 'rgb', 'map', 'display-hdr'):
        for key, worker in WORKERS.items():
            with file.open('rb') as f:
                p = subprocess.run([bench.bin/('decode-'+worker), str(bench.threads), mode],
                                   stdin=f, capture_output=True, check=True, timeout=120)
            data = p.stdout
            if mode == 'meta':
                # %.17g and shortest round-trip notation may differ.
                values = list(map(float, data.split()))
                check(len(values)==24 and values[-1]==entry['base_depth'], 'metadata shape')
                data = json.dumps(values).encode()
            else:
                size = {'rgb':w*h*3*(2 if entry['base_depth']==10 else 1),
                        'map':gw*gh*3*(2 if entry['gain_depth']==10 else 1),
                        'display-hdr':w*h*6}[mode]
                check(len(data)==size, 'incorrect pixel count')
            if mode=='map':
                x, y, headroom = map(float, p.stderr.split())
                check((x,y)==(gw,gh) and math.isclose(headroom,2**values[4],rel_tol=1e-6),
                      'gain geometry or headroom')
            if key=='A':
                reference = data
            else:
                if reference != data:
                    check(diagnostics is not None and mode != 'meta', f'{mode} disagreement')
                    import numpy as np
                    depth = {'rgb':entry['base_depth'], 'map':entry['gain_depth'],
                             'display-hdr':16}[mode]
                    fmt = '<u2' if depth > 8 else 'u1'
                    ref, actual = (np.frombuffer(b, fmt) for b in (reference, data))
                    delta = np.abs(np.subtract(ref, actual, dtype=np.int32))
                    diagnostics.append(dict(case=entry['case'], threads=bench.threads,
                                            mode=mode, codes=int(delta.size),
                                            differing=int(np.count_nonzero(delta)),
                                            max_error=int(delta.max()), original=hashlib.sha256(reference).hexdigest(),
                                            rust=hashlib.sha256(data).hexdigest()))
                    print(diagnostics[-1], flush=True)
                    write(bench.out/'differences.csv', diagnostics)
                hashes[mode] = hashlib.sha256(data).hexdigest()
    return hashes


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work',type=Path,default=DEFAULT)
    ap.add_argument('--data',type=Path,required=True)
    ap.add_argument('--output',type=Path,required=True)
    ap.add_argument('--download',action='store_true')
    ap.add_argument('--verify-only',action='store_true')
    ap.add_argument('--diagnose',action='store_true',
                    help='record mismatches, skip their timing and fail after the sweep')
    ap.add_argument('--all-times',action='store_true',help='include all ten Eric Chan pictures')
    ap.add_argument('--case',action='append',help='restrict to case ID (repeatable)')
    args = ap.parse_args()
    args.heic_decode = None
    args.rounds = 12
    os.umask(0o077)
    args.data.mkdir(parents=True,exist_ok=True)
    bench = Bench(args)
    cases = json.loads(MANIFEST.read_text())
    check(not args.case or set(args.case) <= {e['case'] for e in cases},'unknown case')
    rows, differences = [], []
    for entry in cases:
        case = entry['case']
        if args.case and case not in args.case:
            continue
        print('Checking',case,flush=True)
        file = fetch(entry,args.data,args.download)
        check_both = entry['measure'] or args.all_times
        for cpus in bench.cpus if check_both else bench.cpus[:1]:
            os.sched_setaffinity(0, cpus)
            bench.threads = len(cpus)
            count = len(differences)
            hashes = verify(bench,file,entry, differences if args.diagnose else None)
            exact = count == len(differences)
            if len(cpus)==1:
                expected = hashes
            check(hashes==expected,'parallel output changed')
            if not exact:
                continue
            rows.append(dict(arch=bench.arch,case=case,threads=bench.threads,**hashes))
            write(bench.out/'verified.csv',rows)
            if check_both and not args.verify_only:
                bench.timed(case,file,entry['width'],entry['height'],q='')
    bench.host.update(verified=len(rows), manifest=digest(MANIFEST),
                      public_script=digest(__file__), all_times=args.all_times)
    (bench.out/'host.json').write_text(json.dumps(bench.host,indent=2)+'\n')
    check(not differences, 'pixel mismatch, see differences.csv')


if __name__ == '__main__':
    main()
