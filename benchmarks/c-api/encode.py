#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Encode with both providers and cross-read with both, using the upstream C and C++ headers."""
import argparse
from array import array
from concurrent.futures import ThreadPoolExecutor
import csv
from hashlib import sha256
from math import log10
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from compare import LIB, ROOT, TARGET, cases, require
from metadata_cases import boxes

DOCS = ROOT / 'docs'
PUBLIC = (
    ('libheif', 'examples/example.heic'),
    ('libheif', 'tests/data/rainbow-451x461.heic'),
    ('heic.fyi', 'orientation-6.heic'),
    ('heic-rs', 'tests/fixtures/gradient-512.heic'),
    ('av1-avif', 'testFiles/Link-U/fox.profile0.8bpc.yuv420.avif'),
    ('libavif', 'tests/data/io/kodim03_yuv420_8bpc.avif'),
    ('libavif', 'tests/data/paris_icc_exif_xmp.avif'),
    ('libavif', 'tests/data/sofa_grid1x5_420.avif'),
)
KEYS = 'codec source path format width height quality input_sha256'.split()


def compile_clients(args):
    flags = ['-O2', '-Wall', '-Wextra', '-Werror', '-Wno-deprecated-declarations', '-fPIC',
             '-I' + str(args.prefix / 'include'), '-L' + str(args.prefix / 'lib')]
    if getattr(args, 'sharp', False):
        flags.append('-DHEIF_TEST_SHARP')
    clients = []
    for driver, flag, ext, name in [('CC', 'c11', 'c', 'c'), ('CXX', 'c++17', 'cc', 'cpp')]:
        program = args.work / ('encode-' + name)
        source = Path(__file__).with_suffix('.' + ext)
        subprocess.run([os.getenv(driver, 'cc' if ext == 'c' else 'c++'), '-std=' + flag,
                        *flags, source, '-lheif', '-ldl', '-lcrypto', '-pthread', '-lm', '-o', program], check=True)
        libraries = subprocess.check_output(['readelf', '-d', program], text=True)
        require('Shared library: [libheif.so.1]' in libraries, 'expected shared libheif')
        clients.append(program)
    return clients


def invoke(client, library, op, codec, layout, width, height, quality, src, dst):
    env = dict(os.environ, LD_BIND_NOW='1')
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [str(library.parent), env.get('LD_LIBRARY_PATH')]))
    cmd = [client, library, op, codec, layout, str(width), str(height), str(quality), src, dst]
    result = subprocess.run(cmd, env=env, capture_output=True, timeout=180)
    require(result.returncode == 0, f'{cmd}: {result.returncode} {result.stderr[-600:]}')
    return dst.read_bytes()


def fixture(layout, w, h):
    """Tonal gradients, fine detail, saturated edges and independent coverage."""
    plane = layout.startswith('420')
    wide = layout == '420p10'
    out = array('H' if wide else 'B')
    if plane:
        for p in range(3):
            for y in range((h + 1)//2 if p else h):
                for x in range((w + 1)//2 if p else w):
                    v = (3*x + 2*y + ((x//17 ^ y//13) & 1)*67 + 61*p) % 256
                    out.append(4*v + (x+y+p) % 4 if wide else v)
    else:
        for y in range(h):
            for x in range(w):
                d = ((x//11 ^ y//7) & 1)*41
                out.extend(((2*x+d)%256, (x+3*y)%256, (y+2*x+d)%256))
                if layout in ('rgba', 'opaque'):
                    out.append((x*3+y*5) % 256)
    return out.tobytes()


def expected(layout, src, w, h):
    if layout == 'opaque':
        rgb = bytearray(3*w*h)
        for i in range(3):
            rgb[i::3] = src[i::4]
        return bytes(rgb)
    if layout == 'rot90':
        return b''.join(src[i:i+3] for x in range(w) for y in reversed(range(h)) for i in (3*(y*w+x),))
    return src


def metrics(src, dst, layout):
    """Visible code values. Report coverage independently of the RGB channels."""
    require(len(src) == len(dst), f'{len(src)} source vs {len(dst)} decoded bytes')
    if layout == '420p10':
        src, dst = array('H', src), array('H', dst)
        require(max(dst) < 1024, 'decoded value outside 10-bit range')
    if layout == 'rgba':
        alpha = errors(src[3::4], dst[3::4], 255)
        src, dst = expected('opaque', src, len(src)//4, 1), expected('opaque', dst, len(dst)//4, 1)
    else:
        alpha = ('', '')
    return (*errors(src, dst, 1023 if layout == '420p10' else 255), *alpha)


def errors(src, dst, peak):
    total = worst = 0
    for a, b in zip(src, dst, strict=True):
        delta = abs(a-b)
        total += delta*delta
        if delta > worst:
            worst = delta
    psnr = f'{10*log10(peak*peak*len(src)/total):.5f}' if total else 'inf'
    return psnr, worst


def inputs(args, client):
    if args.public:
        with (DOCS / 'c-read.csv').open() as stream:
            base = {(r['source'], r['path']): r for r in csv.DictReader(stream)}
        samples = {(src, key): (path, digest) for _, src, key, path, digest in cases(args)}
        for source, key in PUBLIC:
            path, digest = samples[source, key]
            r = base[source, key]
            require(sha256(path.read_bytes()).hexdigest() == digest, f'changed sample {path}')
            w, h = map(int, r['original_decoded'].split('x'))
            with TemporaryDirectory(dir=args.work) as folder:
                raw = invoke(client, args.original, 'decode', r['set'].lower(), 'rgb', w, h,
                             75, path, Path(folder)/'source.rgb')
            require(sha256(raw).hexdigest() == r['original_sha256'], f'changed reference decode {path}')
            yield source, key, 'rgb', w, h, 75, raw
    elif args.sharp:
        for layout in ('rgb', 'rgba'):
            for w, h in [(128, 96), (127, 95), (17, 13)]:
                for quality in (35, 75, 95):
                    yield 'synthetic', f'sharp-{w}x{h}', layout, w, h, quality, fixture(layout, w, h)
    else:
        for layout in ('rgb', 'rgba', '420p8', '420p10'):
            raw = fixture(layout, 128, 96)
            for quality in (35, 75, 95, -1):
                yield 'synthetic', 'standard', layout, 128, 96, quality, raw
        for name, layout, w, h in (
            ('odd', 'rgb', 127, 95), ('small', 'rgb', 17, 13),
            ('opaque', 'opaque', 96, 64), ('primary', 'pair', 96, 64), ('rotate', 'rot90', 96, 64)
        ):
            yield 'synthetic', name, layout, w, h, 75, fixture(layout, w, h)


def digest(data):
    return sha256(data).hexdigest()


def media(data):
    """Compare the mdat bytes separately from the file's box structure."""
    payload = b''.join(body for kind, body in boxes(data) if kind == b'mdat')
    require(payload, 'empty media data')
    return payload


def run(args, clients, case):
    codec, (source, key, layout, w, h, quality, raw) = case
    dw, dh = (h, w) if layout == 'rot90' else (w, h)
    src = expected(layout, raw, w, h)
    row = dict(zip(KEYS, (codec, source, key, layout, w, h, 'lossless' if quality < 0 else quality, digest(raw))))
    libraries = {'original': args.original, 'rust': args.rust}
    results = {}
    with TemporaryDirectory(dir=args.work) as folder:
        path = Path(folder)
        pixels = path/'input.raw'
        pixels.write_bytes(raw)
        for label, writer in libraries.items():
            files, views = [], []
            for client in clients:
                image = path / f'{label}-{client.name}.{codec}'
                files.append(invoke(client, writer, 'encode', codec, layout, w, h, quality, pixels, image))
                for name, reader in libraries.items():
                    dest = path / f'{label}-{client.name}-{name}.raw'
                    views.append(invoke(client, reader, 'decode', codec, layout, dw, dh, quality, image, dest))
            require(files[0] == files[1], f'C and C++ wrote different bytes {row} {label}')
            require(all(v == views[0] for v in views), f'cross-read mismatch {row} {label} {list(map(digest, views))}')
            # The first view always uses the original libheif reader.
            results[label] = files[0], views[0]
    (a, da), (b, db) = results.values()
    qa = metrics(src, da, layout)
    qb = qa if da == db else metrics(src, db, layout)
    ma, mb = media(a), media(b)
    if quality < 0:
        require(src == da == db, f'lossless mismatch {row} {qa} {qb}')
    row.update(original_bytes=len(a), rust_bytes=len(b), delta_bytes=len(b)-len(a),
               delta_pct=f'{100*(len(b)-len(a))/len(a):.5f}',
               original_mdat_bytes=len(ma), rust_mdat_bytes=len(mb), same_mdat=int(ma == mb),
               original_psnr=qa[0], rust_psnr=qb[0], original_max=qa[1], rust_max=qb[1],
               original_alpha_psnr=qa[2], rust_alpha_psnr=qb[2],
               original_alpha_max=qa[3], rust_alpha_max=qb[3],
               same_file=int(a == b), same_pixels=int(da == db),
               original_file_sha256=digest(a), rust_file_sha256=digest(b),
               original_decoded_sha256=digest(da), rust_decoded_sha256=digest(db),
               c_cross_read='exact', cpp_cross_read='exact', callback='exact')
    return row


def check(rows, path):
    with (DOCS / ("p20" if path.name.endswith("-sharp.csv") else "") / path.name).open() as stream:
        golden = list(csv.DictReader(stream))
    for a, b in zip(golden, rows, strict=True):
        for field in KEYS + ['c_cross_read', 'cpp_cross_read', 'callback']:
            require(a[field] == str(b[field]), f'changed {field}: {b}')
        # Absolute byte streams can change with x265/libaom versions.
        # Preserve the within-build equality guarantees of each control.
        for key in ('same_pixels', 'same_file', 'same_mdat'):
            require(int(a[key]) <= b[key], f'lost {key}: {b}')
        if a['original_file_sha256'] == b['original_file_sha256']:
            for field in ('delta_bytes', 'rust_decoded_sha256'):
                require(a[field] == str(b[field]), f'changed {field}: {b}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET/'c-api')
    parser.add_argument('--prefix', type=Path, default=LIB/'install')
    parser.add_argument('--rust', type=Path)
    parser.add_argument('--compile-only', action='store_true')
    parser.add_argument('--sharp', action='store_true', help='require standalone SharpYUV defaults in both writers')
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--public', action='store_true', help='eight public RGB sources instead of synthetic controls')
    parser.add_argument('--heic', type=Path, default=TARGET/'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET/'avif-iso/official')
    parser.add_argument('--jobs', type=int, default=1)
    args = parser.parse_args()
    args.work.mkdir(parents=True, exist_ok=True)
    args.original = args.prefix.absolute() / 'lib/libheif.so.1'
    clients = compile_clients(args)
    if args.compile_only:
        return
    require(args.rust and not args.original.samefile(args.rust), 'expected two libraries')
    args.rust = args.rust.absolute()
    require(args.jobs > 0, 'expected positive job count')
    items = [(codec, case) for case in inputs(args, clients[0]) for codec in ('heic', 'avif')]
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        rows = list(pool.map(lambda case: run(args, clients, case), items))
    path = args.work/('c-encode-public.csv' if args.public else 'c-encode.csv')
    if args.sharp:
        path = path.with_name(path.stem + '-sharp.csv')
    with path.open('w', newline='') as output:
        writer = csv.DictWriter(output, fieldnames=list(rows[0]), lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)
    if args.check:
        check(rows, path)
    print(path.name, len(rows), 'controls, within-library C/C++ and both cross-read directions exact')
    for codec in ('heic', 'avif'):
        group = [r for r in rows if r['codec'] == codec]
        print(codec, sum(r['same_pixels'] for r in group), 'same pixels,',
              sum(r['same_mdat'] for r in group), 'same mdat,',
              sum(r['original_bytes'] for r in group), 'vs', sum(r['rust_bytes'] for r in group), 'bytes')


if __name__ == '__main__':
    main()
