#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Sample the full-resolution ISO result against direct double-precision maths."""
import argparse
import csv
import os
from pathlib import Path
from struct import unpack_from
import subprocess
import sys
from tempfile import TemporaryFile

import numpy as np
from highlights import bt2100_linear
from run import SIGNALS, output_signal


def rgb_to_xyz(primaries):
    # Derive each D65 RGB matrix from chromaticities independently of both workers.
    xy = {'Srgb': ((.64,.33),(.30,.60),(.15,.06)),
          'DisplayP3': ((.68,.32),(.265,.69),(.15,.06)),
          'Bt2020': ((.708,.292),(.17,.797),(.131,.046))}[primaries]
    def xyz(x,y):
        return [x/y, 1., (1-x-y)/y]
    m = np.array([xyz(*c) for c in xy]).T
    return m * np.linalg.solve(m, xyz(.3127,.329))


def convert(linear, source, target):
    if source == target:
        return linear
    transform = np.linalg.solve(rgb_to_xyz(target), rgb_to_xyz(source))
    return linear @ transform.T


def icc_curve(photo):
    """Read the single matrix/TRC display profile in the synthetic controls."""
    data = photo.read_bytes()
    start = data.find(b'acsp') - 36
    if start < 0 or data.count(b'acsp') != 1:
        raise ValueError('expected one ICC profile')
    size, = unpack_from('>I', data, start)
    if (not 132 <= size <= 1 << 20 or start + size > len(data)
            or data[start+12:start+24] != b'mntrRGB XYZ '):
        raise ValueError('invalid RGB display profile')
    profile = data[start:start+size]
    count, = unpack_from('>I', profile, 128)
    if count > 1024 or 132 + 12*count > size:
        raise ValueError('invalid ICC directory')
    tags = {}
    for i in range(count):
        key, pos, length = unpack_from('>4sII', profile, 132+12*i)
        if (key in tags or key[:3] in (b'A2B', b'D2B') or pos < 132+12*count
                or pos % 4 or pos+length > size):
            raise ValueError('invalid ICC tag')
        tags[key] = profile[pos:pos+length]
    if any(len(tags.get(k, b'')) != 20 or tags[k][:8] != b'XYZ '+bytes(4)
           for k in (b'rXYZ', b'gXYZ', b'bXYZ', b'wtpt')):
        raise ValueError('missing matrix colourants')
    curve = tags.get(b'rTRC', b'')
    if (len(curve) < 12 or curve[:8] != b'curv'+bytes(4)
            or tags.get(b'gTRC') != curve or tags.get(b'bTRC') != curve):
        raise ValueError('expected matching ICC curveType tags')
    n, = unpack_from('>I', curve, 8)
    if n not in (1, 257) or len(curve) != 12 + 2*n:
        raise ValueError('unexpected ICC curve length')
    values = np.frombuffer(curve, dtype='>u2', offset=12).astype(np.float64)
    if (n == 1 and values[0] == 0) or np.any(np.diff(values) < 0):
        raise ValueError('invalid ICC curve samples')
    return values


def linearise(encoded, transfer, curve=None):
    if transfer == 2 and curve is not None:
        if curve.size == 1:
            return np.power(encoded, curve[0]/256.)
        return np.interp(encoded, np.linspace(0., 1., curve.size), curve/65535.)
    if transfer == 13:
        return np.where(encoded <= .04045, encoded/12.92, ((encoded+.055)/1.055)**2.4)
    if transfer in (16, 18):
        return bt2100_linear(encoded, transfer)
    raise ValueError('unsupported base transfer')


def reconstruct(row, base, log_gain, offset, target_offset, curve=None):
    # Work entirely in float64. Do not clip out-of-gamut components before
    # applying per-channel gains or converting back to the output primaries.
    start, end = float(row['base_stops']), float(row['alt_stops'])
    budget = float(row.get('output_stops') or end)
    weight = (budget - start) / abs(end - start)
    source = row.get('source_primaries')
    output = row.get('output_primaries') or source
    working = source
    if not int(row.get('use_base_colour_space', 1)):
        working = {1:'Srgb', 9:'Bt2020', 12:'DisplayP3'}[int(row['alternate_primaries'])]
    transfer = int(row.get('base_transfer', 13))
    if transfer == 18 and source != 'Bt2020':
        raise ValueError('expected BT.2100 HLG base')
    linear = linearise(base, transfer, curve)
    if weight == 0:
        return convert(linear, source, output), np.exp2(budget)
    linear = convert(linear, source, working)
    recovered = (linear+offset)*np.exp2(log_gain*weight) - target_offset
    return convert(recovered, working, output), np.exp2(budget)


def signal10(linear, transfer):
    """Quantize BT.2100 PQ or HLG from linear RGB relative to SDR white."""
    if transfer == 16:
        p = np.power(linear * 203 / 10000, 2610/16384)
        encoded = ((3424/4096 + (2413/128)*p) / (1 + (2392/128)*p))**(2523/32)
    elif transfer == 18:
        display = linear * 203 / 1000
        y = display @ np.array([.2627, .6780, .0593])
        scale = np.power(y, -1/6, where=y > 0, out=np.zeros_like(y))
        scene = display * scale[..., None]
        encoded = np.sqrt(3*scene)
        high = scene > 1/12
        encoded[high] = .17883277 * np.log(12*scene[high] - .28466892) + .55991073
    else:
        raise ValueError('unsupported output transfer')
    return np.floor(np.clip(encoded, 0., 1.)*1023 + .5)


def check(photo, worker, env, row):
    signal_name = output_signal(row)
    def decode(mode, dest):
        with photo.open('rb') as stream:
            operation = mode if row['mode'] == 'iso' else row['mode'] + '-' + mode
            if mode == 'hdr' and row.get('output_primaries') == 'Bt2020':
                operation = 'display-hdr'
            subprocess.run([worker, '1', operation], stdin=stream, stdout=dest,
                           env=env, stderr=subprocess.PIPE, check=True, timeout=120)

    w, h, mw, mh = [int(row[k]) for k in ('width', 'height', 'map_width', 'map_height')]
    channels = int(row.get('map_channels', 1))
    depth = int(row.get('depth', 8))
    start, end = float(row['base_stops']), float(row['alt_stops'])
    source = {'oppo':'jxrs','iso':'tmap','huawei':'external'}[row['mode']]
    if (row['verified'] != 'True' or row[source+'_equal'] != 'True' or channels not in (1,3)
            or depth not in (8, 10) or not 0 <= min(start, end) < max(start, end) <= 7):
        raise ValueError('expected successfully verified gain map data')
    suffixes = ('', '_g', '_b') if channels == 3 else ('',)
    low, high, gamma, offset, target_offset = [
        np.array([float(row[k+s]) for s in suffixes])
        for k in ('gain_min', 'gain_max', 'gamma', 'base_offset', 'alt_offset')]

    def samples(n):
        edges = np.array([0, 1, 2, 3, n - 4, n - 3, n - 2, n - 1])
        # Include both sides of common tile and strip boundaries.
        x = np.arange(256, n, 256)
        return np.unique(np.clip(np.concatenate((edges, x, x-1,
                         np.linspace(0, n-1, 251).astype(int))), 0, n-1))

    def projection(p, src, dst):
        coord = np.clip((p + .5) * (src / dst) - .5, 0, src-1)
        return np.floor(coord).astype(int), np.ceil(coord).astype(int), coord % 1

    y, x = np.ix_(samples(h), samples(w))
    with TemporaryFile() as rgb, TemporaryFile() as gain, TemporaryFile() as hdr:
        decode('rgb', rgb)
        decode('map', gain)
        decode('hdr', hdr)
        dtype = np.dtype('<u2' if depth == 10 else 'u1')
        if (rgb.tell(),gain.tell(),hdr.tell()) != (3*w*h*dtype.itemsize,mw*mh*channels,6*w*h):
            raise ValueError('incorrect result length')
        codes = np.memmap(rgb, mode='r', dtype=dtype, shape=(h,w,3))
        if depth == 10 and codes.max() > 1023:
            raise ValueError('sample exceeds 10 bits')
        base = codes[y,x] / float((1 << depth)-1)
        data = np.memmap(gain, mode='r', dtype=np.uint8, shape=(mh,mw,channels))
        result = np.memmap(hdr, mode='r', dtype='<u2', shape=(h,w,3))
        y0,y1,fy = projection(y,mh,h)
        x0,x1,fx = projection(x,mw,w)
        fy,fx = fy[:,:,None],fx[:,:,None]
        top = data[y0,x0]*(1-fx) + data[y0,x1]*fx
        bottom = data[y1,x0]*(1-fx) + data[y1,x1]*fx
        value = (top*(1-fy) + bottom*fy) / 255.
        log_gain = low + (high-low)*np.power(value, 1./gamma)
        curve = icc_curve(photo) if int(row.get('base_transfer', 13)) == 2 else None
        reconstructed, headroom = reconstruct(row, base, log_gain, offset, target_offset, curve)
        expected = np.floor(np.clip(reconstructed/headroom,0,1)*65535. + .5)
        diff = np.abs(expected - result[y,x].astype(np.float64))
        if diff.max() > 1:
            raise ValueError(f"{row['name']}: max code error {diff.max()}")
        peak = int(result.max())
        peak_white = peak*headroom/65535.
        transfer = SIGNALS[signal_name][0]
        if transfer in (16, 18):
            # First validate the linear picture independently above. Use
            # its actual rounded words here: a one-code linear error can
            # span many PQ codes near black.
            with TemporaryFile() as signal:
                decode(signal_name+'-hdr', signal)
                if signal.tell() != 6*w*h:
                    raise ValueError('incorrect signal length')
                codes10 = np.memmap(signal, mode='r', dtype='<u2', shape=(h,w,3))
                expected = signal10(result[y,x] * headroom / 65535., transfer)
                diff = np.abs(expected - codes10[y,x].astype(np.float64))
                peak = int(codes10.max())
                if peak > 1023 or diff.max() != 0:
                    raise ValueError(f"{row['name']}: invalid 10-bit output, max error {diff.max()}")
        return (row['name'],diff.size,int((diff==0).sum()),int(diff.max()),
                peak,peak_white)


def main():
    here = Path(__file__).resolve().parent
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--signal', choices=SIGNALS, help='require this output in pixels.csv')
    p.add_argument('--pixels',type=Path,required=True)
    p.add_argument('--sdk',type=Path,default=here.parents[2]/'libde265-rs/target/de265/lib')
    p.add_argument('photos',type=Path,nargs='+')
    args=p.parse_args()
    env=dict(os.environ,LD_BIND_NOW='1',LD_LIBRARY_PATH=str(args.sdk.resolve()))
    if os.environ.get('TURBO_DIR'):
        env['LD_LIBRARY_PATH'] += ':' + os.environ['TURBO_DIR']
    with args.pixels.open() as f:
        rows=list(csv.DictReader(f))
    writer=csv.writer(sys.stdout)
    writer.writerow(['name','channels','exact','max_code_error','max_code','peak_relative_white'])
    for photo,row in zip(args.photos,rows,strict=True):
        output_signal(row, args.signal)
        writer.writerow(check(photo,here/'bin/rust',env,row))
        sys.stdout.flush()


if __name__ == '__main__':
    main()
