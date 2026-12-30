#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise HEIC software animation, SDR conversion and large-image limits."""

import argparse
import csv
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile

from profiles import ROOT, save
from web_public import WORK, manifest, prepare, require
from web_software import reference

HERE = Path(__file__).resolve().parent
MIB = 1024 ** 2
NODE = """
import {readFileSync} from 'node:fs';
import * as api from './webcodecs.mjs';
const {direct} = await import(process.argv[1]);
const module = await WebAssembly.compile(readFileSync('heif_software.wasm'));
const {tasks, paths} = JSON.parse(readFileSync(0, 'utf8'));
const rows = [];
for (const task of tasks)
  rows.push(await direct(api, module, task, name => readFileSync(paths[name])));
console.log(JSON.stringify([process.versions.node, rows]));
"""


def expected(width, height, pixels, timestamp=0, duration=0):
    require(len(pixels) == width * height * 4, 'invalid RGBA8 reference')
    return dict(width=width, height=height, sha=hashlib.sha256(pixels).hexdigest(),
                timestamp=timestamp, duration=duration)


def movie_frames(exe, path, case):
    """The four fixtures start at zero and play contiguously once."""
    data = subprocess.check_output([exe, path, str(len(case['frames']))], timeout=120)
    stream = io.BytesIO(data)
    scale = int(stream.readline())
    pts = 0
    frames = []
    for frame in case['frames']:
        w, h, duration = map(int, stream.readline().split())
        first = (pts * 1_000_000 + scale // 2) // scale
        pts += duration
        end = (pts * 1_000_000 + scale // 2) // scale
        require((first, end - first) == (frame['timestamp'], frame['duration']),
                f"native timing differs from fixture {case['name']}")
        frames.append(expected(w, h, stream.read(w * h * 4), first, end - first))
    require(not stream.read(), 'extra reference pixels')
    return frames


def managed_icc(path, w, h, raw):
    from PIL import Image, ImageCms
    data = path.read_bytes()
    # These three pinned files each have one uncompressed ICC colr property.
    start = data.index(b'acsp') - 36
    require(data[start-4:start] in (b'prof', b'rICC'), 'missing ICC colr property')
    profile = data[start:start + int.from_bytes(data[start:start+4], 'big')]
    frame = Image.frombytes('RGBA', (w, h), raw)
    converted = ImageCms.profileToProfile(
        frame, io.BytesIO(profile), ImageCms.createProfile('sRGB'),
        renderingIntent=ImageCms.Intent.RELATIVE_COLORIMETRIC, outputMode='RGBA',
        flags=ImageCms.Flags.NOOPTIMIZE)
    return converted.tobytes()


def managed_nclx(raw, primaries, target=1):
    """Derive linear RGB matrices from the primary chromaticities and D65."""
    import numpy as np

    def xyz(xy):
        return np.array([[x / y, 1, (1 - x - y) / y] for x, y in xy]).T

    def matrix(xy):
        cols = xyz(xy)
        white = xyz([(0.3127, 0.3290)])[:, 0]
        return cols * np.linalg.solve(cols, white)

    spaces = {
        1: [(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)],
        9: [(0.708, 0.292), (0.170, 0.797), (0.131, 0.046)],
        12: [(0.680, 0.320), (0.265, 0.690), (0.150, 0.060)],
    }
    transform = np.linalg.solve(matrix(spaces[target]), matrix(spaces[primaries]))
    out = np.frombuffer(raw, dtype=np.uint8).reshape((-1, 4)).copy()
    samples = out[:, :3] / 255
    linear = np.where(samples <= 0.04045, samples / 12.92, ((samples + 0.055) / 1.055) ** 2.4)
    rgb = np.clip(linear @ transform.T, 0, 1)
    srgb = np.where(rgb <= 0.0031308, rgb * 12.92, 1.055 * rgb ** (1/2.4) - 0.055)
    out[:, :3] = np.rint(srgb * 255)
    return out.tobytes()


def display_cases(args, temp, samples):
    for name in ('tests/data/rainbow-451x461.heic', 'tests/data/with-alpha-512x512.heic',
                 'display-p3-10bit.heic'):
        path = samples[name]
        w, h, raw = reference(args.reference, path)
        pixels = managed_icc(path, w, h, raw)
        yield 'icc-' + Path(name).stem, path, w, h, pixels

    data = (args.fixtures / 'vfr8.heic').read_bytes()
    tag = b'nclx\x00\x01\x00\x0d\x00\x06\x80'
    require(data.count(tag) >= 1, 'expected BT.709/sRGB cover')
    for p in (1, 9, 12):
        path = temp / f'nclx-{p}.heic'
        path.write_bytes(data.replace(tag, tag[:5] + bytes([p]) + tag[6:], 1))
        w, h, raw = reference(args.reference, path)
        pixels = managed_nclx(raw, p)
        yield f'nclx-{p}', path, w, h, pixels


def prepare_tasks(args, temp):
    paths = {}
    tasks = []

    def add(name, path, frames=(), movie=False, color='srgb', mib=64,
            output=256*MIB, error=None, pixels=None):
        file = f'{name}.heic'
        paths[file] = path
        options = dict(colorSpace=color, maxMemoryBytes=mib * MIB, maxOutputBytes=output)
        task = dict(name=name, file=file, frames=frames, movie=movie, options=options, error=error)
        if pixels is not None:
            file = f'{name}.rgba'
            paths[file] = temp / file
            paths[file].write_bytes(pixels)
            task['reference'] = file
        tasks.append(task)

    cases = json.loads((args.fixtures / 'manifest.json').read_text())
    for case in cases:
        if case['kind'] != 'movie':
            continue
        path = args.fixtures / case['file']
        frames = movie_frames(args.movie_reference, path, case)
        for color in ('source', 'srgb'):
            add(case['name'] + '-' + color, path, frames, movie=True, color=color)
    require(len(tasks) == 8, 'expected four animation fixtures')
    samples = {s['path']: p for s, p in prepare(manifest(), args.data, fetch=False)}
    for name, path, w, h, pixels in display_cases(args, temp, samples):
        add(name, path, [expected(w, h, pixels)], pixels=pixels)
    add('pq10', args.fixtures / 'pq10.heic', error='unsupported-container')
    add('unspecified', args.fixtures / 'example.heic', error='unsupported-container')

    path = samples['large-48mp-grid.heic']
    with (ROOT / 'docs/p15/web-software.csv').open(encoding='utf-8', newline='') as f:
        large = next(r for r in csv.DictReader(f) if r['path'] == path.name)
    w, h = int(large['width']), int(large['height'])
    add('grid48-memory', path, color='source', mib=128, error='limit')
    add('grid48-output', path, color='source', mib=256, output=w*h*4-1, error='limit')
    frame = dict(width=w, height=h, timestamp=0, duration=0, sha=large['reference_sha256'])
    add('grid48', path, [frame], color='source', mib=256, output=w*h*4)
    return tasks, paths


def run(args, tasks, paths):
    from playwright.sync_api import sync_playwright
    from webcodecs import local_page
    app = HERE / 'web_application.mjs'
    proc = subprocess.run(['node', '--input-type=module', '--eval', NODE, app.as_uri()],
                          cwd=args.work, text=True, timeout=600, check=True,
                          input=json.dumps(dict(tasks=tasks, paths={k: str(v.resolve())
                                                                    for k, v in paths.items()})),
                          stdout=subprocess.PIPE)
    version, results = json.loads(proc.stdout)
    yield 'node', version, results
    assets = {'': '<!doctype html><title>HEIC animation</title><canvas></canvas>',
              'web_application.mjs': app, 'heif_software.wasm': args.work / 'heif_software.wasm',
              'webcodecs.mjs': args.work / 'webcodecs.mjs', **paths}
    with sync_playwright() as pw:
        for name in ('chromium', 'firefox'):
            browser = (pw.chromium.launch(executable_path=args.chromium)
                       if name == 'chromium' else pw.firefox.launch())
            page = local_page(browser, assets)
            results = []
            for task in tasks:
                print(name, task['name'], flush=True)
                results.append(page.evaluate(
                    'async t => (await import("./web_application.mjs")).run(t)', task))
            yield name, browser.version, results
            browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/webcodecs')
    parser.add_argument('--reference', type=Path, default=WORK / 'bin/reference')
    parser.add_argument('--movie-reference', type=Path)
    parser.add_argument('--fixtures', type=Path)
    parser.add_argument('--data', type=Path, default=WORK / 'data')
    parser.add_argument('--chromium', default=os.getenv('CHROMIUM'))
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    args.fixtures = args.fixtures or args.work / 'fixtures'
    args.movie_reference = args.movie_reference or args.work / 'web_animation'
    rows = []
    baseline = None
    with tempfile.TemporaryDirectory(dir=args.work) as directory:
        tasks, paths = prepare_tasks(args, Path(directory))
        for name, version, results in run(args, tasks, paths):
            if baseline is None:
                baseline = results
            require(results == baseline, f'{name} and Node.js differ')
            for task, result in zip(tasks, results, strict=True):
                status = result['status']
                frames = result['frames']
                require(status.get('error') == task['error'] and
                        status.get('frames', 0) == len(frames) == len(task['frames']),
                        f"{name} {task['name']} failed: {status}")
                opts = task['options']
                prefix = [name, version, task['name'], opts['colorSpace'], opts['maxMemoryBytes'],
                          opts['maxOutputBytes'], status.get('error', 'decoded')]
                if not frames:
                    rows.append(prefix + [''] * 10)
                for i, frame in enumerate(frames):
                    rows.append(prefix + [i, frame['width'], frame['height'], frame['timestamp'],
                                          frame['duration'], frame['memoryBytes'], frame['sha'],
                                          task['frames'][i]['sha'], frame['changed'], frame['max']])
    save(args.work, 'web-display',
         'runtime version case color memory_cap output_cap status frame width height timestamp_us '
         'duration_us linear_bytes sha256 reference_sha256 changed_bytes max_error', rows, False)
    if args.check:
        require((args.work / 'web-display.csv').read_bytes() ==
                (ROOT / 'docs/p16/web-display.csv').read_bytes(), 'web-display.csv changed')
    print(len(rows), 'rows')


if __name__ == '__main__':
    main()
