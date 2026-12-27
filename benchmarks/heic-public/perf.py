#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Linux HEIC to RGB8. Compare upstream, same-codec Rust and both Rust libraries."""
import argparse
import datetime as dt
from hashlib import sha256
from itertools import permutations
import json
import os
from pathlib import Path
import platform
import re
import subprocess
from tempfile import TemporaryFile

from corpus import WORK, manifest, prepare, require

FIXTURES = (
    ('flat-64', 'flat-64.heic'),
    ('gradient-512', 'gradient-512.heic'),
    ('checker-1024', 'checker-1024.heic'),
    ('photo-2048', 'photo-2048.heic'),
    ('grid-12mp', 'grid-12mp-512px-tiles.heic'),
    ('grid-48mp', 'large-48mp-grid.heic'),
)
BIN = WORK/'bin'
STACK = WORK/'stack'
ORDER = tuple(permutations(('upstream', 'same_codec', 'rust')))
SDK_VERSION = 'v0.1.2'
# Shared library hashes from the published SDKs' BUILD.txt, distinct from the archives.
SDK_SHA256 = {
    'aarch64': '42a3499591b8698805958efbe084467537a9ad8f2f9e03f549c49a950b5c9eee',
    'x86_64': '6e63bf556307c253e0e820db52fd73b119fe51f3348a40a6ac2da23151517483',
}


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def workers(native, sdk, heif):
    """Verify both SONAME resolutions before any scoring."""
    result, links = {}, {}
    for key, exe, lib in [('upstream', 'reference', native), ('same_codec', 'rust', native),
                          ('rust', 'rust', sdk)]:
        env = dict(os.environ, LD_LIBRARY_PATH=f'{lib.resolve()}:{heif.resolve()}', LD_BIND_NOW='1')
        for var in ('LD_PRELOAD', 'LD_AUDIT'):
            env.pop(var, None)
        listing = subprocess.check_output(['ldd', BIN/exe], env=env, text=True)

        def loaded(name, directory):
            line = re.search(r'^\s*'+re.escape(name)+r' => (.*?) \(', listing, re.M)
            target = directory/name
            require(line and target.samefile(line[1]), f'wrong {name} for {key}')
            return digest(target)

        links[key] = dict(worker=digest(BIN/exe), decoder=loaded('libde265.so.0', lib))
        if key == 'upstream':
            links[key]['container'] = loaded('libheif.so.1', heif)
        else:
            require('libheif.so' not in listing, 'unexpected libheif dependency')
        result[key] = (BIN/exe, env)
    require(links['rust']['decoder'] != links['same_codec']['decoder'], 'identical decoder builds')
    require(links['rust']['decoder'] == SDK_SHA256.get(platform.machine()),
            f'expected the official libde265-rs {SDK_VERSION} SDK for this architecture')
    return result, links


def check_pixels(tools, path, threads, width, height):
    """Export once before warmup. Keep verification copies out of timed processes."""
    with TemporaryFile() as reference:
        header = f'{width} {height} 8\n'.encode()
        for key, (exe, env) in tools.items():
            mode = 'check-rgb8' if key == 'upstream' else 'rgb8'
            with TemporaryFile() as out:
                subprocess.run([exe, path, str(threads), mode], stdout=out,
                               check=True, timeout=120, env=env)
                require(out.tell() == len(header)+width*height*3, f'{key}: RGB length')
                out.seek(0)
                require(out.readline() == header, f'{key}: RGB geometry')
                reference.seek(0)
                h = sha256()
                while block := out.read(1 << 20):
                    h.update(block)
                    if key == 'upstream':
                        reference.write(block)
                    else:
                        require(block == reference.read(len(block)), f'{key}: RGB differs')
    return h.hexdigest()


def measure(worker, path, threads, width, height, mode='time-rgb8'):
    exe, env = worker
    proc = subprocess.run([BIN/'rss', exe, path, str(threads), mode], check=True,
                          capture_output=True, timeout=120, env=env, text=True)
    w, h, size, ns = map(int, proc.stdout.split())
    peak = re.fullmatch(r'peak_kib (\d+)\n', proc.stderr)
    require((w, h, size) == (width, height, width*height*3) and ns > 0 and peak
            and int(peak[1]) > 0, 'invalid sample')
    return ns, int(peak[1])


def profile_serial(pair, env, sdk, samples, report):
    """Separate, paired diagnostic. Only serial calls have additive wall times."""
    cpu = report['cpus'][0]
    os.sched_setaffinity(0, [cpu])
    tools = dict(zip(('before', 'after'), pair))
    hashes = {key: digest(exe) for key, exe in tools.items()}
    expected = SDK_SHA256[report['arch']]
    library = sdk/'libde265.so.0'
    for exe in tools.values():
        listing = subprocess.check_output(['ldd', exe], env=env, text=True)
        link = re.search(r'^\s*libde265\.so\.0 => (.*?) \(', listing, re.M)
        require(link and library.samefile(link[1]) and digest(library) == expected,
                'unexpected profiling SDK')
    rows = []
    serial = [r for r in report['rows'] if r['cpus'] == 1]
    for (label, path), row in zip(samples, serial, strict=True):
        require(label == row['label'], 'profile input order')
        data = path.read_bytes()
        width, height = row['width'], row['height']
        size = width*height*3
        trials = {key: [] for key in tools}
        for exe in tools.values():
            with TemporaryFile() as out:
                subprocess.run([exe, 'time', '1', 'emit'], input=data, stdout=out,
                               env=env, check=True, timeout=120)
                require(out.tell() == size, 'profile output length')
                out.seek(0)
                h = sha256()
                while block := out.read(1 << 20):
                    h.update(block)
                require(h.hexdigest() == row['rgb_sha256'], 'profile output differs')
        for i in range(report['warmups'] + report['runs']):
            for key in (reversed(tools) if i % 2 else tools):
                output = subprocess.check_output([tools[key], 'time', '1'], input=data,
                                                 env=env, timeout=120)
                w, h, length, total, codec, calls, *heap = map(int, output.split())
                require((w, h, length) == (width, height, size) and 0 < codec < total
                        and calls > 0 and heap == [0]*4, 'invalid serial stage data')
                if i >= report['warmups']:
                    trials[key].append([total, codec])
        rows.append(dict(label=label, total_codec_ns=trials))
        print(label, 'serial profile verified', flush=True)
    require(digest(library) == expected and hashes == {k:digest(p) for k, p in tools.items()},
            'changed profiler or decoder')
    return dict(cpu=cpu, decoder=expected, workers=hashes, rows=rows)


def inputs(args):
    rows = {Path(r['path']).name:r for r in manifest() if r['source'] in ('heic-rs', 'heic.fyi')}
    paths = prepare([rows[file] for _, file in FIXTURES], args.data, args.download)
    for (label, _), (_, path) in zip(FIXTURES, paths):
        yield label, path
    for i, path in enumerate(args.extra, 1):
        yield f'extra-{i}', path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--native', type=Path, default=STACK/'native/lib', help='libde265 1.1.3 library directory')
    parser.add_argument('--sdk', type=Path, default=STACK/'sdk/de265/lib',
                        help=f'libde265-rs {SDK_VERSION} SDK library directory')
    parser.add_argument('--heif', type=Path, default=STACK/'native/lib', help='libheif 1.23.7 library directory')
    parser.add_argument('--data', type=Path, default=WORK/'data')
    parser.add_argument('--download', action='store_true', help='fetch missing pinned public inputs')
    parser.add_argument('--extra', type=Path, nargs='+', default=[], help='optional local HEIC files')
    parser.add_argument('--output', type=Path, required=True, help='new, local JSON report')
    parser.add_argument('--cpus', help='two or four logical CPU IDs, first also used for serial')
    parser.add_argument('--verify-only', action='store_true')
    parser.add_argument('--profile-pair', type=Path, nargs=2, metavar=('BEFORE', 'AFTER'),
                        help='profile two heic-worker binaries on the first CPU after scoring')
    args = parser.parse_args()
    os.umask(0o077)
    available = sorted(os.sched_getaffinity(0))
    # Prefer separate physical cores when Linux exposes SMT topology.
    cpus = list(map(int, args.cpus.split(','))) if args.cpus else available[:2]
    if not args.cpus and len(available) > 2:
        topology = Path('/sys/devices/system/cpu')
        siblings = [topology/f'cpu{n}/topology/thread_siblings_list' for n in available]
        if all(f.is_file() for f in siblings):
            groups = [f.read_text() for f in siblings]
            cpus[1] = next((i for i, group in zip(available, groups) if group != groups[0]), cpus[1])
    require(len(cpus) in (2, 4) and len(set(cpus)) == len(cpus)
            and set(cpus) <= set(available), 'expected two or four available CPUs')
    require(not args.output.exists(), 'choose a new output path')
    tools, links = workers(args.native, args.sdk, args.heif)
    rows = []
    model = re.search(r'^(?:model name|CPU part)\s*:\s*(.+)$',
                      Path('/proc/cpuinfo').read_text(), re.M)
    report = dict(arch=platform.machine(), cpus=cpus, kernel=platform.release(), links=links, sdk=SDK_VERSION,
                  date=dt.datetime.now(dt.timezone.utc).date().isoformat(),
                  cpu=model[1] if model else 'unknown',
                  runs=0 if args.verify_only else 12, warmups=0 if args.verify_only else 2, rows=rows)
    samples = list(inputs(args))
    for label, path in samples:
        before = digest(path)
        output = subprocess.check_output([BIN/'rust', path, '1', 'info'], env=tools['rust'][1])
        w, h, bits, alpha, _, grid = map(int, output.split())
        require(not alpha and w*h > 0, 'expected opaque primary')
        previous = None
        for budget in ([cpus[:1], cpus] if grid else [cpus[:1]]):
            os.sched_setaffinity(0, budget)
            n = len(budget)
            rgb = check_pixels(tools, path, n, w, h)
            require(previous in (None, rgb), 'different pixels with parallel tiles')
            previous = rgb
            trials = {k:[] for k in tools}
            if not args.verify_only:
                # Across six permutations every worker occupies each slot twice.
                for order in (ORDER[0], ORDER[-1]):
                    for key in order:
                        measure(tools[key], path, n, w, h)
                for order in ORDER*2:
                    for key in order:
                        trials[key].append(measure(tools[key], path, n, w, h))
            require(before == digest(path), 'input changed')
            rows.append(dict(label=label, width=w, height=h, bits=bits, grid=grid, cpus=n,
                             rgb_sha256=rgb, trials_ns_kib=trials))
            print(label, w, h, n, 'CPUs, verified', flush=True)
    require(workers(args.native, args.sdk, args.heif)[1] == links, 'worker changed')
    if args.profile_pair:
        report['profile'] = profile_serial(args.profile_pair, tools['rust'][1], args.sdk, samples, report)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open('x', encoding='utf-8') as out:
        json.dump(report, out, indent=2)
        out.write('\n')


if __name__ == '__main__':
    main()
