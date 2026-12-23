#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Time ISO 21496-1 in-memory HEIC to oriented linear RGB16 or BT.2100 RGB10."""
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
ISO_FIELDS = ('use_base_colour_space', 'alternate_primaries', 'base_transfer', 'depth')
SIGNALS = {'linear': (8, 16), 'pq': (16, 10), 'hlg': (18, 10)}


def operation(mode, protocol, display, signal):
    if display and mode in ('time', 'hdr'):
        return ('display' if signal == 'linear' else signal) + '-' + mode
    return mode if protocol == 'iso' else protocol + '-' + mode


def output_signal(row, requested=None):
    """Old records without a transfer field always describe linear RGB16."""
    pair = int(row.get('output_transfer', 8)), int(row.get('output_depth', 16))
    for name, spec in SIGNALS.items():
        if pair != spec:
            continue
        if requested is not None and name != requested:
            raise ValueError('signal differs from pixel record')
        if name != 'linear' and (row['mode'] != 'iso' or row.get('output_primaries') != 'Bt2020'):
            raise ValueError('expected ISO BT.2020 output')
        return name
    raise ValueError('invalid output transfer or depth')


def parse_meta(data, protocol):
    parts = data.split()
    colour = []
    if protocol == 'iso':
        if len(parts) not in (14, 24):
            raise ValueError('invalid ISO gain metadata record')
        parts, colour = parts[:-4], list(map(int, parts[-4:]))
        use_base, alt, transfer, depth = colour
        if (use_base not in (0, 1) or alt not in ((2,) if use_base else (1, 9, 12))
                or transfer not in (2, 13, 16, 18) or depth not in (8, 10)):
            raise ValueError('invalid ISO colour metadata')
    if len(parts) not in (10, 20):
        raise ValueError('invalid gain metadata record')
    return [*map(int, parts[:3]), *map(float, parts[3:]), *colour]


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


def libraries(exe, lib, heif, turbo):
    dirs = [lib] if heif is None else [lib, heif]
    if turbo:
        dirs.append(turbo)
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
    if 'libturbojpeg.so.0' in listing:
        if not turbo:
            raise RuntimeError('set TURBO_DIR or pass --turbo to identify the JPEG decoder')
        links['turbojpeg'] = check('libturbojpeg.so.0', turbo)
    return env, links


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--photos', type=Path, nargs='+', required=True)
    parser.add_argument('--output', type=Path, required=True)
    variant = parser.add_mutually_exclusive_group()
    variant.add_argument('--display-bt2020', action='store_true',
                         help='ISO BT.2020, up to one stop of display headroom')
    parser.add_argument('--signal', choices=SIGNALS, default='linear',
                        help='PQ and HLG require --display-bt2020 and emit 10-bit RGB')
    variant.add_argument('--huawei-external', action='store_true',
                         help='damaged Huawei profile, experimental externally supplied curve')
    variant.add_argument('--oppo', action='store_true', help='separate OPPO jxrs cohort')
    parser.add_argument('--turbo', type=Path, default=os.environ.get('TURBO_DIR'))
    parser.add_argument('--parallel', action='store_true')
    parser.add_argument('--cpu', help='one, two or four comma-separated logical CPU IDs')
    parser.add_argument('--upstream', type=Path, default=HERE.parent/'de265-compare/upstream')
    parser.add_argument('--sdk', type=Path, default=HERE.parents[2]/'libde265-rs/target/de265/lib')
    parser.add_argument('--runs', type=int, default=12)
    parser.add_argument('--verify-only', action='store_true')
    args = parser.parse_args()
    if args.signal != 'linear' and not args.display_bt2020:
        parser.error('--signal pq/hlg requires --display-bt2020')
    transfer, depth = SIGNALS[args.signal]
    protocol = 'oppo' if args.oppo else 'huawei' if args.huawei_external else 'iso'
    os.umask(0o077)
    cpus = sorted({int(i) for i in (args.cpu or ('0,1,3,4' if args.parallel else '4')).split(',')})
    if (len(cpus) not in ((2, 4) if args.parallel else (1,)) or
            not set(cpus) <= os.sched_getaffinity(0)):
        parser.error('specify CPUs available to this process')
    if args.runs <= 0 or args.runs % 2:
        parser.error('runs must be positive and even')
    os.sched_setaffinity(0, cpus)
    env, links = {}, {}
    heif = args.upstream/'checkout/target/libheif-bench/install/lib'
    libs = {'A': args.upstream/'de265-install/lib', 'D': args.sdk}
    for key in 'AD':
        env[key], links[key] = libraries(EXE[key], libs[key], heif if key == 'A' else None, args.turbo)
    if args.oppo and ('turbojpeg' not in links['A'] or
                      links['A']['turbojpeg'] != links['D'].get('turbojpeg')):
        raise RuntimeError('expected the same libturbojpeg in both workers')
    if links['A']['decoder'] == links['D']['decoder']:
        raise RuntimeError('identical decoders')
    sources = [(f'I{n:02}', path, sha(path)) for n, path in enumerate(args.photos, 1)]
    if len({x[2] for x in sources}) != len(sources):
        raise ValueError('duplicate input')
    out = args.output
    out.mkdir(parents=True, exist_ok=False)
    workers = str(len(cpus))
    meta = dict(start=now(), cpus=cpus, threads={'A': 1, 'D': len(cpus)}, grid_default=len(cpus) if args.parallel else 0,
                composite_workers=len(cpus), links=links, launcher=sha(LAUNCHER), driver=sha(Path(__file__)),
                kernel=platform.release(), arch=platform.machine(), runs=0 if args.verify_only else args.runs,
                warmup=0 if args.verify_only else 2, requested=len(sources), order=['AD','DA'], mode=protocol,
                signal=args.signal, output_transfer=transfer, output_depth=depth,
                metric=f'In-memory HEIC with {protocol} metadata through map and base decode to {args.signal} RGB{depth}. Whole wait4 ru_maxrss, no subtraction.')

    if args.display_bt2020:
        meta.update(output_primaries='Bt2020', display_headroom_stops=1.0)
    if args.huawei_external:
        meta.update(curve='external', adaptation='reference ignores fragment-only essential rloc')

    def save():
        (out/'metadata.json').write_text(json.dumps(meta, indent=2)+'\n')

    def one(key, path, mode, pixels):
        with path.open('rb') as src:
            op = operation(mode, protocol, args.display_bt2020, args.signal)
            r = subprocess.run([LAUNCHER, EXE[key], workers, op], env=env[key], stdin=src,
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
        if mode == 'primaries':
            name = r.stdout.decode('ascii').strip()
            if name not in ('Srgb', 'DisplayP3', 'Bt2020'):
                raise ValueError('unknown primary colour space')
            return name
        if mode == 'meta':
            return parse_meta(r.stdout, protocol)
        if mode == 'time':
            w,h,size,ns = map(int,r.stdout.split())
            if size != w*h*6 or ns <= 0:
                raise ValueError('invalid output')
            return w,h,ns,int(m[2])

    def verify(name, path):
        result = dict(name=name, mode=protocol, primary='grid', depth=8,
                      output_transfer=transfer, output_depth=depth)
        fields = ['base_id','tmap_id','gain_id','base_stops','alt_stops']
        gain_fields = ['gain_min','gain_max','gamma','base_offset','alt_offset']
        values = one('A',path,'meta',subprocess.PIPE)
        if values != one('D',path,'meta',subprocess.PIPE):
            raise ValueError('gain input IDs or parameters differ')
        channels = 3 if len(values) in (20, 24) else 1
        result['map_channels'] = channels
        # An unsuffixed column stores the shared or red-channel parameter.
        for suffix in (('', '_g', '_b') if channels == 3 else ('',)):
            fields.extend(k + suffix for k in gain_fields)
        if protocol == 'iso':
            fields.extend(ISO_FIELDS)
        result.update(zip(fields,values,strict=True))
        # RGB10 stores three little-endian words, without rescaling the
        # significant bits. The gain raster always remains 8-bit.
        rgb_bytes = 6 if result['depth'] == 10 else 3
        hlg = result.get('base_transfer') == 18
        if args.display_bt2020 or hlg or result.get('use_base_colour_space') == 0:
            result['source_primaries'] = one('D',path,'primaries',subprocess.PIPE)
        if hlg and result['source_primaries'] != 'Bt2020':
            raise ValueError('expected BT.2100 HLG base')
        if args.display_bt2020:
            low, high = sorted((result['base_stops'], result['alt_stops']))
            result.update(output_primaries='Bt2020', output_stops=max(low, min(1., high)))
        source = {'oppo': 'jxrs', 'huawei': 'external', 'iso': 'tmap'}[protocol]
        result[source + '_equal'] = True
        for mode in ['map', 'rgb', 'hdr']:
            with TemporaryFile() as a, TemporaryFile() as d:
                ai = one('A',path,mode,a)
                di = one('D',path,mode,d)
                if mode == 'map':
                    if ai != di or not (1 <= ai[2] <= 128):
                        raise ValueError('map geometry or headroom mismatch')
                    w,h,headroom = ai
                    result.update(map_width=w,map_height=h,headroom=headroom)
                if mode == 'rgb':
                    # Infer the output from supported layouts. The timed
                    # workers must both report the same actual dimensions.
                    layouts = [(k,w*k,h*k) for k in (1,2,4)]
                    if channels == 1 and h % 2 == 0 and result['gamma'] == 1:
                        layouts.append((4,w*4,h*4-4))
                    choices = [v for v in layouts if a.tell() == rgb_bytes*v[1]*v[2]]
                    if not choices and protocol == 'iso' and (channels == 3 or result['gamma'] == 1):
                        # Fractional sizes cannot be inferred from the gain
                        # image. Probe both workers before scoring.
                        aw,ah,_,_ = one('A',path,'time',subprocess.PIPE)
                        dw,dh,_,_ = one('D',path,'time',subprocess.PIPE)
                        if channels == 3:
                            proportional = w <= aw <= 4*w and h <= ah <= 4*h and aw*h == ah*w
                        else:
                            proportional = (2*w <= aw <= 4*w and 2*h <= ah <= 4*h
                                            and 2*abs(aw*h-ah*w) <= 3*max(aw,ah))
                        if (aw,ah) == (dw,dh) and proportional:
                            choices.append((0,aw,ah))
                    if len(choices) != 1:
                        raise ValueError('unsupported gain map scale')
                    factor,w,h = choices[0]
                    result.update(width=w,height=h,scale=factor)
                size = w*h*{'map':channels,'rgb':rgb_bytes,'hdr':6}[mode]
                if a.tell()!=size or d.tell()!=size:
                    raise ValueError(f'{mode} size mismatch')
                a.seek(0)
                d.seek(0)
                for i in range(0,size,1<<20):
                    aa,dd = a.read(1<<20),d.read(1<<20)
                    if aa!=dd:
                        first = i + next(j for j,p in enumerate(zip(aa,dd)) if p[0]!=p[1])
                        raise ValueError(f'{mode} mismatch at byte {first}')
                result[mode+'_equal']=True
        return dict(result,verified=True,different_pixels=0)

    save()
    checks, trials, summary = [], [], []
    for name,path,digest in sources:
        try:
            info = verify(name,path)
        except (ValueError,RuntimeError,subprocess.TimeoutExpired) as exc:
            info = dict(name=name,verified=False,error=str(exc))
        checks.append(info)
        layout = 'Y8' if info.get('map_channels') == 1 else 'RGB8'
        print(name, f"{protocol} gain {layout} base RGB{info['depth']} {args.signal} RGB{depth} OK"
              if info['verified'] else info['error'], flush=True)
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
                        trials.append(dict(name=name,mode=protocol,round=rnd+1,position=pos,group=k,ns=ns,peak_kib=kib))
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
            row['D_both']=row['A_ms']>=2*row['D_ms'] and 7*row['A_mib']>=10*row['D_mib']
            summary.append(row)
            write(out/'trials.csv',trials)
            write(out/'summary.csv',summary)
            print(('{name}: {A_ms:.2f} -> {D_ms:.2f} ms, {A_mib:.2f} -> {D_mib:.2f} MiB, '
                   '{D_speedup:.3f}x {D_reduction:.2%}').format(**row),flush=True)
    for k in 'AD':
        if libraries(EXE[k],libs[k],heif if k=='A' else None, args.turbo)[1]!=links[k]:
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
