#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""AVIF ISO gain cross-reading, quality and whole-stack HDR decoding."""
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
DEFAULT = HERE.parents[1]/'target/avif-iso'
WORKERS = {'A': 'original', 'D': 'rust'}
CROPS = {'P': (3024, 4032, 1536, 1152, 1), 'T': (3840, 2160, 1920, 1056, 3)}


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
        r['memory_pass'] = 10*r['D_mib'] <= 7*r['A_mib']
        r['both'] = r['time_pass'] and r['memory_pass']
        result.append(r)
    return result


class Bench:
    def __init__(self, args):
        self.bin = args.work/'bin'
        self.out = args.output
        self.out.mkdir(parents=True, exist_ok=False)
        self.arch = platform.machine()
        self.trials = []
        self.quality = []
        self.rounds = args.rounds
        self.threads = 1
        self.cpus = [[1], [0,1]] if self.arch == 'aarch64' else [[4],[0,1,3,4]]
        check(set(sum(self.cpus, [])) <= os.sched_getaffinity(0), 'unavailable CPU set')
        links = {}
        for key, engine in WORKERS.items():
            for op in ('encode','decode'):
                path = self.bin/(op+'-'+engine)
                output = subprocess.check_output(['ldd',path],text=True)
                check('not found' not in output, 'missing libraries')
                libs = {k:digest(p) for k,p in re.findall(
                    r'lib(heif|aom|dav1d|de265|x265)\.so[^ ]* => (\S+)',output)}
                links[key+op] = dict(worker=digest(path), **libs)
                check(('heif' in libs)==(key=='A'), 'wrong container library')
        for op, codec in [('encode','aom'),('decode','dav1d')]:
            check(links['A'+op][codec]==links['D'+op][codec], 'different '+codec)
        check(links['Aencode']['heif']==links['Adecode']['heif'], 'different libheif')
        check('aom' not in links['Ddecode'], 'decoder loaded unused libaom')
        if args.heic_decode:
            output = subprocess.check_output(['ldd',args.heic_decode],text=True)
            lib = re.search(r'libde265\.so[^ ]* => (\S+)',output)
            check(lib and 'not found' not in output, 'missing HEIC input decoder')
            links['input'] = dict(worker=digest(args.heic_decode),de265=digest(lib[1]))
        self.host = dict(arch=self.arch, cpus=self.cpus, rounds=0 if args.verify_only else self.rounds,
                         warmups=0 if args.verify_only else 2,
                         kernel=platform.release(), links=links, launcher=digest(self.bin/'rss'),
                         script=digest(__file__), checks=digest(HERE/'inspect_gain.py'))

    def call(self, key, operation, file, *args, map_shape=None):
        path = self.bin/(operation+'-'+WORKERS[key])
        with file.open('rb') as f:
            p = subprocess.run([self.bin/'rss',path,str(self.threads),*map(str,args)],
                               stdin=f, capture_output=True, timeout=180)
        if p.returncode:
            raise RuntimeError(f'{key} {operation} {args} failed {p.stderr[-450:]!r}')
        messages = p.stderr.strip().splitlines()
        check(messages and messages[-1].startswith(b'peak_kib '), 'no wait4 record')
        if args[-1]=='map':
            check(len(messages)==2 and tuple(map(float,messages[0].split()))==map_shape,
                  'unexpected gain dimensions or headroom')
        else:
            check(len(messages)==1, f'unexpected messages {messages[:2]!r}')
        return p.stdout,int(messages[-1].split()[1])

    @staticmethod
    def crop(key, path, decoder):
        width,height,w,h,c = CROPS[key]
        result = []
        for mode, n, step in [('rgb',3,1), ('map',c,2)]:
            with path.open('rb') as f:
                a = subprocess.check_output([decoder,'1',mode],stdin=f,timeout=180)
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
            file = directory/(case+key+'.avif')
            file.write_bytes(data)
            info, payload, configs, altr = extract(data,w,h,c)
            row[key+'_hidden'] = int(info[6][0])
            row[key+'_tmap_hidden'] = int(info[7][0])
            row[key+'_altr'] = altr
            check((info[6][0],info[7][0],altr) == ((1,0,True) if key=='D' else (0,1,False)),
                  'unexpected gain/tmap visibility or group')
            blobs[key] = (payload,configs)
            decoded = {}
            for mode in ('meta','rgb','map','display-hdr'):
                a,d = [self.call(stack,'decode',file,mode,map_shape=(w//2,h//2,4))[0]
                       for stack in WORKERS]
                check(a==d and len(a), f'{case} Q{q} {key} output disagreement {mode}')
                decoded[mode] = a
            check(list(map(float,decoded['meta'].split())) ==
                  [1,7,6,0,2]+[0,2,1,1/64,1/64]*c+[1,2,13,8], 'metadata changed')
            check(len(decoded['rgb'])==w*h*3 and len(decoded['map'])==w*h//4*c,
                  'incorrect plane length')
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
        row['streams_equal'] = sum(aa[i]==da[i] for i in range(2,7))
        row['configs_equal'] = sum(av[i]==dv[i] for i in range(2,7))
        row['metadata_equal'] = aa[7]==da[7]
        row['pixels_equal'] = outputs['A']==outputs['D']
        row['cross_read'] = True
        self.quality.append(row)
        write(self.out/'quality.csv',self.quality)

    def direct(self, directory, raw, w, h):
        # Single images exercise a different graph from the timed 2x2 grids.
        # Reverse bases are synthetic and written by the Rust encoder only.
        rows = []
        for op, transfer, depth in [('single', 13, 8), ('pq', 16, 10), ('hlg', 18, 10)]:
            data = self.call('D', 'encode', raw, w, h, 3, 90, op)[0]
            path = directory/'direct.avif'
            path.write_bytes(data)
            for mode in ('meta', 'rgb', 'map', 'display-hdr'):
                a, d = [self.call(k, 'decode', path, mode,
                                  map_shape=(w//2, h//2, 4 if depth==8 else 1))[0]
                        for k in WORKERS]
                check(a==d and len(a), f'{op} output disagreement {mode}')
                if mode == 'meta':
                    expected = ([0, 2] if depth == 8 else [2, 0])
                    check(list(map(float, a.split())) == [1, 3, 2]+expected+
                          [0, 2, 1, 1/64, 1/64]*3+[1, 2, transfer, depth],
                          f'{op} metadata changed')
                else:
                    check(len(a) == {'rgb':w*h*(3 if depth==8 else 6),'map':w*h*3//4,
                                     'display-hdr':w*h*6}[mode], 'wrong output length')
            rows.append(dict(arch=self.arch, threads=self.threads, case=op, depth=depth,
                             transfer=transfer, bytes=len(data), cross_read=True))
        write(self.out/'direct.csv',rows)

    def timed(self, case, src, w, h, q=90, *, alpha=False):
        mode = 'display-rgba-time' if alpha else 'display-time'
        expected = w*h*(8 if alpha else 6)
        for r in range(-1,self.rounds+1):
            for key in ('AD' if r%2 else 'DA'):
                result,peak = self.call(key,'decode',src,mode)
                width,height,size,ns = map(int,result.split())
                check((width,height,size)==(w,h,expected), 'incorrect decode dimensions')
                check(ns>0 and peak>0, 'invalid measurement')
                if r>0:
                    self.trials.append(dict(arch=self.arch,threads=self.threads,case=case,
                                            q=q,op='decode',round=r,engine=key,ns=ns,kib=peak,bytes=size))
        summary = aggregate(self.trials)
        write(self.out/'trials.csv',self.trials)
        write(self.out/'summary.csv',summary)
        row = summary[-1]
        print(case, self.threads, 'decode %.2f -> %.2f ms, %.2f -> %.2f MiB, %.3fx %.2f%%' %
              (row['A_ms'],row['D_ms'],row['A_mib'],row['D_mib'],row['speed'],row['saving']*100),flush=True)

    def run(self, args, directory):
        expected = json.loads(args.checksums.read_text()) if args.checksums else None
        for case, path in [('S',None),('P',args.phone),('T',args.three)]:
            if case!='S' and path is None and args.raw is None:
                continue
            w,h,c = (512,384,3) if case=='S' else CROPS[case][2:]
            raw = directory/(case+'.bin')
            if args.raw:
                raw.write_bytes((args.raw/case).read_bytes())
            else:
                raw.write_bytes(synthetic() if path is None else self.crop(case,path,args.heic_decode))
            check(raw.stat().st_size==w*h*3+w*h//4*c,'wrong raw length')
            if expected is not None:
                check(digest(raw)==expected[case], 'fixture mismatch')
            print('Input verified',case,w,h,c,flush=True)
            original = target(*arrays(raw.read_bytes(),w,h,c))
            for cpus in self.cpus:
                os.sched_setaffinity(0,cpus)
                self.threads = len(cpus)
                if case == 'S' and self.threads == 1:
                    self.direct(directory,raw,w,h)
                for q in (80,90):
                    self.verify(directory,case,raw,w,h,c,q,original)
                if not args.verify_only:
                    # Both decoders read the same verified Q90 Rust output.
                    self.timed(case,directory/(case+'D.avif'),w,h)
        self.host.update(verified_files=2*len(self.quality),
                         timed_operations=sorted({r['op'] for r in self.trials}))
        (self.out/'host.json').write_text(json.dumps(self.host,indent=2)+'\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work',type=Path,default=DEFAULT)
    parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--raw',type=Path,help='directory containing the S, P and T raw inputs')
    parser.add_argument('--phone',type=Path)
    parser.add_argument('--three',type=Path)
    parser.add_argument('--heic-decode',type=Path,help='HEIC worker for source preparation only')
    parser.add_argument('--checksums',type=Path)
    parser.add_argument('--rounds',type=int,default=12)
    parser.add_argument('--verify-only',action='store_true')
    args = parser.parse_args()
    if args.raw and (args.phone or args.three or args.heic_decode):
        parser.error('--raw cannot be combined with HEIC inputs')
    if (args.phone or args.three) and not args.heic_decode:
        parser.error('--phone and --three require --heic-decode')
    check(__debug__ and args.rounds>0 and args.rounds%2==0, 'expected even rounds and Python assertions')
    os.umask(0o077)
    with TemporaryDirectory(dir=args.work) as directory:
        Bench(args).run(args,Path(directory))


if __name__=='__main__':
    main()
