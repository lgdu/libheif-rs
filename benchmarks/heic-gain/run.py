#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""HEIC ISO gain encoding, cross-reading, quality and whole-process measurements."""
import argparse
import csv
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
from tempfile import TemporaryDirectory

import numpy as np

from inspect_gain import extract

HERE = Path(__file__).resolve().parent
DEFAULT = HERE.parents[1]/'target/gain-encode'
WORKERS = {'A': 'original', 'D': 'rust'}
CROPS = {'P': (3024, 4032, 1536, 1152, 1), 'T': (3840, 2160, 1920, 1056, 3)}
WARN = b'x265 [error]: unable to set thread affinity for NUMA node mask'


def digest(path):
    with open(path, 'rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def write(path, rows):
    with open(path, 'w', newline='') as f:
        w = csv.DictWriter(f, fieldnames=rows[0], lineterminator='\n')
        w.writeheader()
        w.writerows(rows)


def check(cond, reason):
    if not cond:
        raise ValueError(reason)


def arrays(raw, w, h, c):
    data = np.frombuffer(raw, dtype=np.uint8)
    return data[:3*w*h].reshape(h, w, 3), data[3*w*h:].reshape(h//2, w//2, c)


def synthetic():
    # Short ramps, hard boundaries, fine low-amplitude texture.
    y, x = np.mgrid[:384, :512]
    base = np.stack([x//2, y*2//3, (x*3+y*2) % 256], axis=-1)
    texture = ((x*71 + y*357 + (x ^ y)*17) >> 4) % 13
    base = (base + texture[:, :, None]).clip(0, 255).astype(np.uint8)
    y, x = np.mgrid[:192, :256]
    gain = np.stack([x, y*4//3, (x+y) % 256], axis=-1)
    return base.tobytes() + gain.astype(np.uint8).tobytes()


def metric(ref, image, peak):
    delta = np.subtract(ref, image, dtype=np.float64)
    mse = np.square(delta).mean()
    return (float(abs(delta).mean()), None if mse == 0 else float(10*math.log10(peak**2/mse)))


def target(base, gain):
    """Independent one-stop BT.2020 reconstruction in linear light."""
    def expand(a, axis):
        n = a.shape[axis]
        t = np.clip((np.arange(2*n)+0.5)/2-0.5, 0, n-1)
        i = t.astype(int)
        f = (t-i).reshape((-1, 1, 1) if axis == 0 else (1, -1, 1))
        return a.take(i, axis=axis)*(1-f) + a.take(np.minimum(i+1, n-1), axis=axis)*f
    g = expand(expand(gain.astype(np.float64)/255, 1), 0)
    a = base.astype(np.float64)/255
    lin = np.where(a <= 0.04045, a/12.92, ((a+0.055)/1.055)**2.4)
    boosted = (lin+1/64)*np.exp2(g)-1/64
    mat = np.array([[0.6274038959, 0.3292830384, 0.0433130657],
                    [0.0690972894, 0.9195403951, 0.0113623156],
                    [0.0163914389, 0.0880133079, 0.8955952532]])
    return np.floor((boosted @ mat.T * (65535/2)).clip(0, 65535)+0.5).astype('<u2')


def aggregate(trials):
    by = {}
    for r in trials:
        key = tuple(r[k] for k in ('arch','threads','case','q','op'))
        by.setdefault(key, []).append(r)
    result = []
    for key, group in by.items():
        r = dict(zip(('arch','threads','case','q','op'), key))
        for k in WORKERS:
            samples = [v for v in group if v['engine']==k]
            r[k+'_ms'] = statistics.median(int(v['ns']) for v in samples)/1e6
            r[k+'_mib'] = max(int(v['kib']) for v in samples)/1024
        r['speed'] = r['A_ms']/r['D_ms']
        r['saving'] = 1-r['D_mib']/r['A_mib']
        r['time_pass'] = r['speed'] >= 2
        r['memory_pass'] = r['D_mib'] <= 0.7*r['A_mib']
        r['both'] = r['time_pass'] and r['memory_pass']
        result.append(r)
    return result


class Bench:
    def __init__(self, args):
        self.bin = args.work/'bin'
        self.out = args.output
        self.out.mkdir(parents=True, exist_ok=False)
        self.arch = platform.machine()
        self.env = {'A': os.environ.copy(), 'D': os.environ.copy()}
        self.env['D']['LD_LIBRARY_PATH'] = str(args.sdk.resolve()) + ':' + os.environ['LD_LIBRARY_PATH']
        self.link_control = getattr(args, 'link_control', False)
        self.controls = []
        self.check_tiles = getattr(args, 'check_tiles', False)
        self.tiles = []
        self.serial = {}
        self.trials = []
        self.quality = []
        self.warn = 0
        self.rounds = args.rounds
        self.threads = 1
        self.cpus = [[1], [0,1]] if self.arch == 'aarch64' else [[4],[0,1,3,4]]
        check(set(sum(self.cpus, [])) <= os.sched_getaffinity(0), 'unavailable CPU set')
        links = {}
        for key, engine in WORKERS.items():
            for op in ['encode','decode']:
                path = self.bin/(op+'-'+engine)
                output = subprocess.check_output(['ldd',path],env=self.env[key],text=True)
                check('not found' not in output, 'missing libraries')
                libs = {k:digest(p) for k,p in re.findall(r'lib(heif|de265|x265)\.so[^ ]* => (\S+)',output)}
                links[key+op] = dict(worker=digest(path), **libs)
                check(('heif' in libs)==(key=='A'), 'wrong container library')
        check('x265' not in links['Ddecode'], 'decoder loaded unused x265, rebuild with build.sh')
        check(links['Adecode']['de265']!=links['Ddecode']['de265'], 'same decoder')
        check(links['Aencode']['x265']==links['Dencode']['x265'], 'different x265')
        if self.link_control:
            path = self.bin/'decode-combined'
            output = subprocess.check_output(['ldd',path],env=self.env['D'],text=True)
            check('not found' not in output and 'libheif.so' not in output, 'wrong control libraries')
            libs = {k:digest(p) for k,p in re.findall(r'lib(de265|x265)\.so[^ ]* => (\S+)',output)}
            check(libs['de265']==links['Ddecode']['de265'], 'control decoder changed')
            links['combined'] = dict(worker=digest(path), **libs)
        self.host = dict(arch=self.arch, cpus=self.cpus, rounds=self.rounds, warmups=2,
                         kernel=platform.release(), links=links, launcher=digest(self.bin/'rss'),
                         script=digest(__file__), checks=digest(HERE/'inspect_gain.py'))

    def call(self, key, operation, file, *args, control=False):
        path = self.bin/('decode-combined' if control else operation+'-'+WORKERS[key])
        with file.open('rb') as f:
            p = subprocess.run([self.bin/'rss',path,str(self.threads),*map(str,args)],
                               stdin=f, capture_output=True, env=self.env[key], timeout=180)
        if p.returncode:
            raise RuntimeError(f'{key} {operation} {args} failed {p.stderr[-450:]!r}')
        messages = p.stderr.strip().splitlines()
        check(messages and messages[-1].startswith(b'peak_kib '), 'no wait4 record')
        others = [x for x in messages[:-1] if x and x!=WARN]
        self.warn += len(messages)-1-len(others)
        if args[-1]!='map':
            check(not others, f'unexpected messages {others[:2]!r}')
        return p.stdout,int(messages[-1].split()[1])

    def crop(self, key, path):
        width,height,w,h,c = CROPS[key]
        result = []
        for mode, n, step in [('rgb',3,1), ('map',c,2)]:
            a = self.call('A','decode',path,mode)[0]
            d = self.call('D','decode',path,mode)[0]
            check(a==d, 'source disagreement')
            arr = np.frombuffer(a, np.uint8).reshape(height//step,width//step,n)
            x,y = ((width-w)//4)*2//step, ((height-h)//4)*2//step
            region = arr[y:y+h//step,x:x+w//step]
            if key=='P' and mode=='rgb':
                # Display P3 to sRGB; gamut clipping applies to the benchmark input.
                v = region.astype(np.float64)/255
                lin = np.where(v<=0.04045,v/12.92,((v+0.055)/1.055)**2.4)
                matrix = np.array([[1.22494018,-0.22494018,0],[-0.04205695,1.04205695,0],
                                   [-0.01963755,-0.07863605,1.09827360]])
                v = (lin @ matrix.T).clip(0,1)
                s = np.where(v<=0.0031308,12.92*v,1.055*v**(1/2.4)-0.055)
                region = np.floor(255*s+0.5).astype(np.uint8)
            result.append(region.tobytes())
        return b''.join(result)

    def verify(self, directory, case, raw, w, h, c, q, original):
        row = dict(arch=self.arch, threads=self.threads, case=case, width=w, height=h, channels=c, q=q)
        blobs, outputs = {}, {}
        for key in WORKERS:
            data = self.call(key,'encode',raw,w,h,c,q,'file')[0]
            row[key+'_bytes'] = len(data)
            file = directory/(case+key+'.heic')
            file.write_bytes(data)
            info, payload, props = extract(data)
            row[key+'_hidden'] = int(info[6][0])
            blobs[key] = (payload,props)
            decoded = {}
            for mode in ('meta','rgb','map','display-hdr'):
                a,d = [self.call(stack,'decode',file,mode)[0] for stack in WORKERS]
                check(a==d and len(a), f'{key} output disagreement {mode}')
                decoded[mode] = a
            check(list(map(float,decoded['meta'].split())) ==
                  [1,7,6,0,2]+[0,2,1,1/64,1/64]*c+[1,2,13,8], 'metadata changed')
            outputs[key] = decoded
            inputs = arrays(raw.read_bytes(),w,h,c)
            images = arrays(decoded['rgb']+decoded['map'],w,h,c)
            actual = np.frombuffer(decoded['display-hdr'], '<u2').reshape(h,w,3)
            independent = target(*images)
            err = int(abs(actual.astype(np.int32)-independent).max())
            check(err<=1, f'independent linear reference differs by {err}')
            row[key+'_max_code'] = err
            for name, ref, image, peak in zip(['sdr','gain','hdr'], [*inputs,original],
                                             [*images,actual],[255,255,65535]):
                mae, psnr = metric(ref,image,peak)
                row[key+'_'+name+'_mae'] = mae
                row[key+'_'+name+'_psnr'] = psnr
        (aa,av),(da,dv) = blobs.values()
        if self.check_tiles:
            # One encoder thread per tile. Only the gain retains the full budget.
            if self.threads == 1:
                self.serial[q] = tuple((da[i], dv[i]['hvcC']) for i in range(2, 6))
            else:
                self.verify_tiles(directory, case, raw, w, h, c, q, original, da, dv, row)
        row['streams_equal'] = sum(aa[i]==da[i] for i in range(2,7))
        row['parameter_sets_equal'] = sum(av[i]['hvcC'][22:]==dv[i]['hvcC'][22:] for i in range(2,7))
        row['metadata_equal'] = aa[7]==da[7]
        row['pixels_equal'] = outputs['A']==outputs['D']
        row['cross_read'] = True
        self.quality.append(row)
        write(self.out/'quality.csv', self.quality)
        return row

    def verify_tiles(self, directory, case, raw, w, h, c, q, original, payload, props, ref):
        file = directory/(case+'-parallel.heic')
        data = self.call('D','encode',raw,w,h,c,q,'tiles')[0]
        file.write_bytes(data)
        info, blocks, attributes = extract(data)
        tiles = tuple((blocks[i], attributes[i]['hvcC']) for i in range(2, 6))
        check(tiles == self.serial[q], 'tile order, parameters or compressed data changed')
        check(info[6][0] and blocks[6] == payload[6] and blocks[7] == payload[7] and
              attributes[6] == props[6], 'gain texture or metadata changed')
        row = dict(arch=self.arch, threads=self.threads, case=case, q=q,
                   default_bytes=ref['D_bytes'], tile_bytes=len(data), tiles_equal=4,
                   gain_equal=True, metadata_equal=True)
        decoded = {}
        for mode in ('meta','rgb','map','display-hdr'):
            a,d = [self.call(key,'decode',file,mode)[0] for key in WORKERS]
            check(a==d and len(a), f'tile output disagreement {mode}')
            decoded[mode] = a
        inputs = arrays(raw.read_bytes(),w,h,c)
        images = arrays(decoded['rgb']+decoded['map'],w,h,c)
        actual = np.frombuffer(decoded['display-hdr'],'<u2').reshape(h,w,3)
        error = int(abs(actual.astype(np.int32)-target(*images)).max())
        check(error<=1,'parallel tile reconstruction changed')
        for name, before, after, peak in zip(['sdr','gain','hdr'], [*inputs,original],
                                             [*images,actual],[255,255,65535]):
            row[name+'_psnr'] = metric(before,after,peak)[1]
        row.update(max_code=error,cross_read=True)
        self.tiles.append(row)
        write(self.out/'tiles.csv', self.tiles)

    def timed(self, case, op, q, src, params, sizes):
        for r in range(-1,self.rounds+1):
            for key in ('AD' if r%2 else 'DA'):
                if op=='encode':
                    result,peak = self.call(key,op,src,*params,q,'time')
                    ns,size = map(int,result.split())
                    check(size == sizes[key+'_bytes'], 'encoded size changed')
                else:
                    result,peak = self.call(key,'decode',src,'display-time')
                    w,h,size,ns = map(int,result.split())
                    check((w,h)==params[:2] and size==w*h*6, 'incorrect decode dimensions')
                check(ns>0 and peak>0, 'invalid measurement')
                if r>0:
                    self.trials.append(dict(arch=self.arch,threads=self.threads,case=case,
                                            q=q,op=op,round=r,engine=key,ns=ns,kib=peak,bytes=size))
        summary = aggregate(self.trials)
        write(self.out/'trials.csv', self.trials)
        write(self.out/'summary.csv',summary)
        row = summary[-1]
        print(case, self.threads, op, '%.2f -> %.2f ms, %.2f -> %.2f MiB, %.3fx %.2f%%' %
              (row['A_ms'],row['D_ms'],row['A_mib'],row['D_mib'],row['speed'],row['saving']*100),flush=True)

    def check_control(self, case, src, w, h):
        # Diagnostic only, outside the alternating acceptance trials.
        a = self.call('D','decode',src,'display-hdr')[0]
        b = self.call('D','decode',src,'display-hdr',control=True)[0]
        check(len(a)==w*h*6 and a==b, 'combined decoder output changed')
        del a,b
        for r in range(-1, self.rounds+1):
            result,kib = self.call('D','decode',src,'display-time',control=True)
            width,height,size,ns = map(int,result.split())
            check((width,height,size)==(w,h,w*h*6) and ns>0 and kib>0,'control shape or time')
            if r>0:
                self.controls.append(dict(arch=self.arch,threads=self.threads,case=case,
                                          q=90,round=r,ns=ns,kib=kib,bytes=size,pixels_equal=True))
        write(self.out/'control.csv', self.controls)

    def run(self, args, directory):
        for case, path in [('S',None),('P',args.phone),('T',args.three)]:
            if case!='S' and path is None:
                continue
            w,h,c = (512,384,3) if case=='S' else CROPS[case][2:]
            raw = directory/(case+'.bin')
            raw.write_bytes(synthetic() if path is None else self.crop(case,path))
            if args.checksums:
                expected = json.loads(args.checksums.read_text())
                check(digest(raw)==expected[case], 'fixture mismatch')
            print('Input verified',case,w,h,c,flush=True)
            original = target(*arrays(raw.read_bytes(),w,h,c))
            for cpus in self.cpus:
                os.sched_setaffinity(0,cpus)
                self.threads = len(cpus)
                for q in [80,90]:
                    row = self.verify(directory,case,raw,w,h,c,q,original)
                if not args.verify_only:
                    if not getattr(args, 'decode_only', False):
                        self.timed(case,'encode',90,raw,(w,h,c),row)
                    source = directory/(case+'D.heic')
                    self.timed(case,'decode',90,source,(w,h,c),row)
                    if self.link_control:
                        self.check_control(case,source,w,h)
        self.host.update(numa_warnings=self.warn,verified_files=2*len(self.quality),
                         tile_files=len(self.tiles), timed_operations=sorted({r['op'] for r in self.trials}))
        (self.out/'host.json').write_text(json.dumps(self.host,indent=2)+'\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=DEFAULT)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--sdk', type=Path, required=True)
    parser.add_argument('--phone', type=Path)
    parser.add_argument('--three', type=Path)
    parser.add_argument('--checksums', type=Path)
    parser.add_argument('--rounds', type=int, default=12)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--verify-only', action='store_true')
    mode.add_argument('--decode-only', action='store_true',
                      help='verify both writers but time only decoding and HDR composition')
    parser.add_argument('--check-tiles', action='store_true',
                        help='also verify concurrent tile outputs without timing them')
    parser.add_argument('--link-control', action='store_true',
                        help='also measure the combined feature build outside the acceptance trials')
    args = parser.parse_args()
    if args.link_control and args.verify_only:
        parser.error('--link-control requires timing')
    check(__debug__ and args.rounds>0 and args.rounds%2==0, 'expected even rounds and Python assertions')
    os.umask(0o077)
    with TemporaryDirectory(dir=args.work) as directory:
        Bench(args).run(args,Path(directory))


if __name__=='__main__':
    main()
