#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""One original-header client. Use matching codecs unless explicitly testing a pinned SDK."""
import argparse
import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import re
import shlex
from statistics import median
import subprocess
import sys

from compare import BENCH, LIB, TARGET, cases, require
from encode import PUBLIC

# Ubuntu runners also have a system module called perf (Linux tools).
sys.path.insert(0, str(BENCH / 'heic-public'))
from p20_goals import TRIALS
from perf import SDK_SHA256, SDK_VERSION, digest


def provider(work, library, *, executable="rgb8", meter=None, sdk=None):
    env = dict(os.environ, LD_BIND_NOW='1')
    for var in ('LD_PRELOAD', 'LD_AUDIT'):
        env.pop(var, None)
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [str(library.parent),
        str(meter.parent) if meter else '', str(sdk/'libde265-rs/lib') if sdk else '',
        env.get('LD_LIBRARY_PATH')]))
    listing = subprocess.check_output(['ldd', work / executable], env=env, text=True)
    paths = dict(re.findall(r'^\s*(\S+) => (.*?) \(', listing, re.M))
    require('not found' not in listing, 'unresolved dependency')
    if meter:
        require(meter.samefile(paths[meter.name]) and listing.index(meter.name) < listing.index('libc.so.6'),
                'wrong diagnostic clock or unable to observe worker creation')
    require(Path(paths['libheif.so.1']).samefile(library), 'wrong libheif provider')
    dav1d, = [name for name in paths if name.startswith('libdav1d.so.')]
    return env, [Path(paths[so]).resolve() for so in ('libde265.so.0', dav1d)]


def check_providers(original, candidate, rust, sdk):
    hevc, av1 = original
    other, av1_other = candidate
    require(av1 == av1_other, 'dav1d changed')
    if sdk is None:
        require(hevc == other, 'native decoders differ')
        return
    require(rust.samefile(sdk/'lib/libheif.so.1'), 'wrong SDK library')
    require(other.samefile(sdk/'libde265-rs/lib/libde265.so.0')
            and digest(other) == SDK_SHA256[platform.machine()] and digest(hevc) != digest(other),
            f'expected isolated libde265 and the official libde265-rs {SDK_VERSION} SDK')


def pixels(work, env, path, n, fmt):
    data = subprocess.check_output([work/'rgb8', path, str(n), 'check-'+fmt], env=env, timeout=120)
    line, raw = data.split(b'\n', 1)
    width, height, bits = map(int, line.split())
    require(width > 0 and height > 0 and bits == 8 and len(raw) == width*height*3, 'invalid RGB8')
    return width, height, raw


def measure(work, env, path, n, fmt, geometry):
    proc = subprocess.run([work/'rss', work/'rgb8', path, str(n), 'time-'+fmt], env=env,
                          text=True, capture_output=True, timeout=120, check=True)
    width, height, size, ns = map(int, proc.stdout.split())
    peak = re.fullmatch(r'peak_kib (\d+)\n', proc.stderr)
    require((width, height) == geometry and size == width*height*3 and ns > 0 and peak
            and int(peak[1]) > 0, 'invalid measurement')
    return ns, int(peak[1])


def rounding(work, path, reference):
    """Isolate compiler contraction in yuv2rgb.cc, without replacing the scored library."""
    build = LIB/'build'
    variant = work/'fused'
    variant.mkdir(exist_ok=True)
    obj = variant/'yuv2rgb.cc.o'
    library = variant/'libheif.so.1'
    entry, = [e for e in json.loads((build/'compile_commands.json').read_text())
              if e['file'].endswith('/yuv2rgb.cc')]
    command = shlex.split(entry['command'])
    command[command.index('-o') + 1] = str(obj)
    if platform.machine() == 'x86_64':
        require('fma' in Path('/proc/cpuinfo').read_text().split(), 'FMA replay needs an FMA CPU')
        command.append('-mfma')
    subprocess.run([*command, '-ffp-contract=fast'], cwd=entry['directory'], check=True)
    link = shlex.split((build/'libheif/CMakeFiles/heif.dir/link.txt').read_text())
    link = [a for a in link if '--dependency-file=' not in a]
    link[link.index('-o') + 1] = str(library)
    link[link.index('CMakeFiles/heif.dir/color-conversion/yuv2rgb.cc.o')] = str(obj)
    subprocess.run(link, cwd=build/'libheif', check=True)
    env, dependencies = provider(work, library)
    require(dependencies == reference[1], 'FMA control changed decoders')
    a = pixels(work, reference[0], path, 1, 'rgb8')
    b = pixels(work, env, path, 1, 'rgb8')
    require(a[:2] == b[:2], 'different geometry')
    delta = [abs(x-y) for x, y in zip(a[2], b[2]) if x != y]
    with (work/'c-rounding.csv').open('w', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow('arch,sample,channels,changed,max_abs,reference_sha256,fused_sha256'.split(','))
        writer.writerow([platform.machine(), path.name, len(a[2]), len(delta), max(delta, default=0),
                         sha256(a[2]).hexdigest(), sha256(b[2]).hexdigest()])
    print(f'FMA control: {len(delta)} of {len(a[2])} channel values changed, max {max(delta, default=0)}')


def public_inputs(args):
    sources = {(src, name): (codec, path, digest) for codec, src, name, path, digest in cases(args)}
    for src, name in PUBLIC:
        codec, path, digest = sources[src, name]
        yield codec, src, name, path, digest, (1, 2)


def benchmark(args, work, cpus, inputs=None):
    require(not args.original.samefile(args.rust), 'choose distinct libraries')
    original = provider(work, args.original)
    rust = provider(work, args.rust, sdk=args.sdk)
    check_providers(original[1], rust[1], args.rust, args.sdk)
    providers = [original[0], rust[0]]
    rows = []
    raw = []
    if inputs is None:
        inputs = public_inputs(args)
    for codec, src, name, path, digest, budgets in inputs:
        require(sha256(path.read_bytes()).hexdigest() == digest, 'input changed')
        if name == 'examples/example.heic':
            rounding(work, path, original)
        fmt = 'avif-rgb8' if codec == 'AVIF' else 'rgb8'
        prior = None
        for n in budgets:
            os.sched_setaffinity(0, cpus[:n])
            image = pixels(work, providers[0], path, n, fmt)
            require(image == pixels(work, providers[1], path, n, fmt), f'{path}: RGB8 differs')
            require(prior is None or prior == image, f'{path}: parallel RGB8 differs')
            prior = image
            trials = [[], []]
            for run in range(-2, TRIALS):
                for i in ((0, 1) if run % 2 == 0 else (1, 0)):
                    trial = measure(work, providers[i], path, n, fmt, image[:2])
                    if run >= 0:
                        trials[i].append(trial)
                        raw.append([platform.machine(), codec, src, name, n, run+1,
                                    ('original', 'rust')[i], *trial])
            row = [platform.machine(), codec, src, name, *image[:2], n, sha256(image[2]).hexdigest()]
            for values in trials:
                row.extend([median(t for t, _ in values), max(m for _, m in values)])
            print(codec, path.name, n, row[-4:], flush=True)
            rows.append(row)
    with (work/'c-rgb8.csv').open('w', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow('arch codec source path width height cpus rgb_sha256 original_median_ns '
                        'original_peak_kib rust_median_ns rust_peak_kib'.split())
        writer.writerows(rows)
    if args.sdk:
        with (work/'c-full-trials.csv').open('w', newline='') as f:
            writer = csv.writer(f, lineterminator='\n')
            writer.writerow('arch codec source path cpus trial engine ns peak_kib'.split())
            writer.writerows(raw)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--original', type=Path, required=True)
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--sdk', type=Path, help='test the relocated SDK with its own HEVC decoder')
    parser.add_argument('--heic', type=Path, default=TARGET/'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET/'avif-iso/official')
    args = parser.parse_args()
    cpus = sorted(os.sched_getaffinity(0))
    require(len(cpus) >= 2, 'need at least two CPUs')
    try:
        benchmark(args, args.work.resolve(), cpus)
    finally:
        os.sched_setaffinity(0, cpus)


if __name__ == '__main__':
    main()
