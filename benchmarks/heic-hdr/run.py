#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Time memory-resident HEIC to oriented, full-headroom linear RGB16."""
import argparse
import csv
import datetime as dt
import hashlib
import json
import os
import platform
import re
import struct
import subprocess
from pathlib import Path
from statistics import median
from tempfile import TemporaryFile

HERE = Path(__file__).resolve().parent
BIN = HERE/'bin'
LAUNCHER = BIN/'rss'
EXE = {'A': BIN/'reference', 'D': BIN/'rust'}


def now():
    return dt.datetime.now(dt.timezone.utc).isoformat()


def sha(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def write(path, rows):
    with path.open('w', newline='') as f:
        writer = csv.DictWriter(f, list(dict.fromkeys(k for row in rows for k in row)))
        writer.writeheader()
        writer.writerows(rows)


def libraries(exe, lib, heif):
    dirs = [lib] if heif is None else [lib, heif]
    env = dict(os.environ, LD_LIBRARY_PATH=':'.join(str(p.resolve()) for p in dirs), LD_BIND_NOW='1')
    for key in ['LD_PRELOAD', 'LD_AUDIT']:
        env.pop(key, None)
    listing = subprocess.check_output(['ldd', exe], env=env, text=True)

    def check(name, folder):
        match = re.search(r'^\s*' + re.escape(name) + r' => (.*?) \(', listing, re.M)
        if not match or not (folder/name).samefile(match[1]):
            raise RuntimeError('incorrect library: ' + name)
        return sha(folder/name)

    links = dict(worker=sha(exe), decoder=check('libde265.so.0', lib))
    if heif:
        links['container'] = check('libheif.so.1', heif)
    elif 'libheif.so' in listing:
        raise RuntimeError('unexpected upstream libheif in Rust worker')
    return env, links


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--photos', type=Path, nargs='+', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--parallel', action='store_true')
    parser.add_argument('--cpu', help='one or four comma-separated logical CPU IDs')
    parser.add_argument('--upstream', type=Path, default=HERE.parent/'de265-compare/upstream')
    parser.add_argument('--sdk', type=Path, default=HERE.parents[2]/'libde265-rs/target/de265/lib')
    parser.add_argument('--runs', type=int, default=12)
    parser.add_argument('--verify-only', action='store_true')
    parser.add_argument('--ram-check', action='store_true',
                        help='use Linux memfd for untimed pixel comparisons')
    args = parser.parse_args()
    os.umask(0o077)
    cpus = sorted({int(i) for i in (args.cpu or ('0,1,3,4' if args.parallel else '4')).split(',')})
    if len(cpus) != (4 if args.parallel else 1) or not set(cpus) <= os.sched_getaffinity(0):
        parser.error('specify CPUs available to this process')
    if args.runs <= 0 or args.runs % 2:
        parser.error('runs must be positive and even')
    os.sched_setaffinity(0, cpus)
    env, links = {}, {}
    heif = args.upstream/'checkout/target/libheif-bench/install/lib'
    libs = {'A': args.upstream/'de265-install/lib', 'D': args.sdk}
    for key in 'AD':
        env[key], links[key] = libraries(EXE[key], libs[key], heif if key == 'A' else None)
    if links['A']['decoder'] == links['D']['decoder']:
        raise RuntimeError('identical decoders')
    sources = [(f'P{n:02}', path, sha(path)) for n, path in enumerate(args.photos, 1)]
    if len({x[2] for x in sources}) != len(sources):
        raise ValueError('duplicate input')
    out = args.output
    out.mkdir(parents=True, exist_ok=False)
    workers = str(len(cpus))
    meta = dict(start=now(), cpus=cpus, threads={'A': 1, 'D': len(cpus)}, grid_default=4 if args.parallel else 0,
                composite_workers=len(cpus), links=links, launcher=sha(LAUNCHER), driver=sha(Path(__file__)),
                kernel=platform.release(), arch=platform.machine(), runs=0 if args.verify_only else args.runs,
                warmup=0 if args.verify_only else 2, requested=len(sources), order=['AD','DA'], mode='hdr',
                metric='In-memory HEIC through map and base decode to linear RGB16. Whole wait4 ru_maxrss, no subtraction.')

    def save():
        (out/'metadata.json').write_text(json.dumps(meta, indent=2)+'\n')

    def one(key, path, mode, pixels):
        with path.open('rb') as src:
            r = subprocess.run([LAUNCHER, EXE[key], workers, mode], env=env[key], stdin=src,
                               stdout=pixels, stderr=subprocess.PIPE, timeout=120)
        if r.returncode:
            raise RuntimeError(f'{key} {mode} exit {r.returncode} {r.stderr[:175]!r}')
        m = re.fullmatch(rb'(.*?)peak_kib (\d+)\n', r.stderr, re.S)
        if not m or not int(m[2]):
            raise RuntimeError('missing peak')
        if mode == 'map':
            w, h, head = m[1].split()
            return int(w), int(h), struct.unpack('f', struct.pack('f', float(head)))[0]
        if m[1]:
            raise RuntimeError(f'{key} {mode} unexpected stderr')
        if mode == 'time':
            w,h,size,ns = map(int,r.stdout.split())
            if size != w*h*6 or ns <= 0:
                raise ValueError('invalid output')
            return w,h,ns,int(m[2])

    def verify(name, path):
        result = dict(name=name, mode='hdr', primary='grid', depth=8)
        layers = hashlib.sha256()

        def storage():
            if args.ram_check:
                return os.fdopen(os.memfd_create('hdr-check'), 'w+b')
            return TemporaryFile()

        for mode in ['map', 'rgb', 'hdr']:
            with storage() as a, storage() as d:
                ai = one('A',path,mode,a)
                di = one('D',path,mode,d)
                if mode == 'map':
                    if ai != di or not (1 <= ai[2] <= 128):
                        raise ValueError('map geometry or headroom mismatch')
                    w,h,headroom = ai
                    result.update(width=w*2,height=h*2,map_width=w,map_height=h,headroom=headroom)
                size = w*h*{'map':1,'rgb':12,'hdr':24}[mode]
                if a.tell()!=size or d.tell()!=size:
                    raise ValueError(f'{mode} size mismatch')
                a.seek(0)
                d.seek(0)
                pixels = hashlib.sha256()
                for i in range(0,size,1<<20):
                    aa,dd = a.read(1<<20),d.read(1<<20)
                    if aa!=dd:
                        first = i + next(j for j,p in enumerate(zip(aa,dd)) if p[0]!=p[1])
                        raise ValueError(f'{mode} mismatch at byte {first}')
                    pixels.update(aa)
                    if mode != 'hdr':
                        layers.update(aa)
                result[mode+'_equal']=True
                result[mode+'_sha256']=pixels.hexdigest()
        return dict(result,verified=True,different_pixels=0,layers_sha256=layers.hexdigest())

    save()
    checks, trials, summary = [], [], []
    for name,path,digest in sources:
        try:
            info = verify(name,path)
        except (ValueError,RuntimeError,subprocess.TimeoutExpired) as exc:
            info = dict(name=name,verified=False,error=str(exc))
        checks.append(info)
        print(name, 'Y8 RGB8 HDR16 OK' if info['verified'] else info['error'], flush=True)
        write(out/'pixels.csv',checks)
    meta['accepted'] = sum(x['verified'] for x in checks)
    save()
    if not args.verify_only:
        for i, ((name,path,digest),item) in enumerate(zip(sources,checks)):
            if not item['verified']:
                continue
            if sha(path)!=digest:
                raise RuntimeError('source changed')
            vals = {'A': [], 'D': []}
            for rnd in range(-2,args.runs):
                for pos,k in enumerate(meta['order'][(i+rnd)%2],1):
                    w,h,ns,kib = one(k,path,'time',subprocess.PIPE)
                    if (w,h)!=(item['width'],item['height']):
                        raise ValueError(f'{name} {k} wrong dimensions')
                    if rnd>=0:
                        trials.append(dict(name=name,mode='hdr',round=rnd+1,position=pos,group=k,ns=ns,peak_kib=kib))
                        vals[k].append((ns,kib))
            if sha(path)!=digest:
                raise RuntimeError('source changed')
            row = dict(item)
            for k,v in vals.items():
                row[k+'_ms']=median(x[0] for x in v)/1e6
                row[k+'_mib']=max(x[1] for x in v)/1024
                row[k+'_median_mib']=median(x[1] for x in v)/1024
            row['D_speedup']=row['A_ms']/row['D_ms']
            row['D_reduction']=1-row['D_mib']/row['A_mib']
            # Only the separate layer probes can score libheif's own time.
            row['D_memory_ok']=7*row['A_mib']>=10*row['D_mib']
            summary.append(row)
            write(out/'trials.csv',trials)
            write(out/'summary.csv',summary)
            print(('{name}: {A_ms:.2f} -> {D_ms:.2f} ms, {A_mib:.2f} -> {D_mib:.2f} MiB, '
                   '{D_speedup:.3f}x {D_reduction:.2%}').format(**row),flush=True)
    for k in 'AD':
        if libraries(EXE[k],libs[k],heif if k=='A' else None)[1]!=links[k]:
            raise RuntimeError('binary changed')
    if sha(LAUNCHER)!=meta['launcher'] or sha(Path(__file__))!=meta['driver']:
        raise RuntimeError('driver changed')
    meta.update(end=now(),measurements=len(trials))
    save()
    print(f"{meta['accepted']}/{len(checks)} verified, {len(trials)} scored trials")
    if meta['accepted']!=len(checks):
        raise SystemExit(1)

if __name__=='__main__':
    main()
