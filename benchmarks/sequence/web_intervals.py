#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise independently timed HEVC Alpha, fragmented B frames and ICC v4 in Workers."""
import argparse
import csv
import io
from itertools import accumulate, product
import os
from pathlib import Path
from struct import pack
import tempfile

from interop import DURATIONS, ROOT, frames, require, run
from web_display import MIB, WORK, expected, managed_icc, prepare_tasks, reference, run as runtimes
from web_tracks import add, lut_profile, prem, read, record, set_profile, shift_chunks, word
from profiles import save


def independent(color, mask):
    """Copy an independently encoded auxv track. Double its clock without retiming."""
    start = color.index(b'moov') - 4
    mdat = mask.index(b'mdat') - 4
    body = mask[mdat:mask.index(b'moov')-4]
    aux = bytearray(mask[mask.rindex(b'trak')-4:])
    shift_chunks(aux, start - mdat)
    mdhd = aux.index(b'mdhd')
    for pos in (mdhd + 16, mdhd + 20):
        add(aux, pos, read(aux, pos))
    for kind in (b'stts', b'ctts'):
        index = aux.index(kind)
        for j in range(read(aux, index+8)):
            pos = index + 16 + 8*j
            aux[pos:pos+4] = pack('>I', read(aux, pos)*2 & 0xffffffff)
    movie = bytearray(color[start:color.rindex(b'trak')-4]) + aux
    movie[:4] = word(len(movie))
    return color[:start] + body + movie


def source(args, temp, depth, times, name):
    """Obtain the original libheif RGBA bytes before separating the two tracks."""
    path = temp / f'{name}.heic'
    run(args.writer, 'write', 'heic', path, depth, 1, 6, 1, 75, 2, 0, data=frames(depth, 1, times))
    raw = io.BytesIO(run(args.movie_reference, path, len(times), 1).stdout)
    require(raw.readline() == b'1000\n', 'movie clock')
    result = {}
    for pts, duration in zip(accumulate(times, initial=0), times):
        require(raw.readline() == f'64 64 {duration}\n'.encode(), 'source timing')
        result[pts] = raw.read(64*64*4)
    require(not raw.read(), 'extra frames')
    return path.read_bytes(), result


def join(rgb, alpha, premultiplied):
    boundaries = sorted(rgb.keys() | alpha.keys()) + [sum(DURATIONS)]
    result = []
    for start, end in zip(boundaries, boundaries[1:]):
        if start in rgb:
            base = rgb[start]
        if start in alpha:
            coverage = alpha[start][3::4]
        frame = bytearray(base)
        frame[3::4] = coverage
        if premultiplied:
            for i, a in enumerate(coverage):
                for p in range(4*i, 4*i+3):
                    frame[p] = min(255, (frame[p]*255+a//2)//a) if a else 0
        result.append(expected(64, 64, frame, start*1000, (end-start)*1000))
    return result


def animation(args, temp):
    tasks, paths = [], {}
    for depth, times in [(8, (40, 73, 22, 152, 47)), (10, (21, 21, 35, 40, 60, 31, 15, 27, 13, 40, 31))]:
        require(sum(times) == sum(DURATIONS), 'mismatched animation length')
        primary, rgb = source(args, temp, depth, DURATIONS, f'base{depth}')
        secondary, mask = source(args, temp, depth, times, f'aux{depth}')
        split = independent(primary, secondary)
        for typ, payload, ref in [('sync', primary, join(rgb, rgb, False)),
                                  ('split', split, join(rgb, mask, False)),
                                  ('prem', prem(bytearray(split)), join(rgb, mask, True))]:
            ordinary = temp / f'{typ}{depth}.heic'
            ordinary.write_bytes(payload)
            fragments = temp / f'{typ}{depth}-fragmented.heic'
            run(args.fragment, ordinary, fragments)
            require(fragments.read_bytes().count(b'moof') > 1, 'expected multiple fragments')
            for path in (ordinary, fragments):
                types = run(Path('ffprobe'), '-v', 'error', '-show_entries',
                            'frame=stream_index,pict_type', '-of', 'csv=p=0', path).stdout.splitlines()
                require(b'0,B' in types and b'1,B' in types, 'expected B pictures on both tracks')
                paths[path.name] = path
                options = dict(maxMemoryBytes=64*MIB, maxOutputBytes=16384, colorSpace='source',
                               maxFrames=len(ref), maxTotalOutputBytes=len(ref)*16384,
                               reuseOutput=path == fragments)
                task = dict(name=path.stem, file=path.name, options=options, movie=True, error=None,
                            ids=[1], transparent=True, frames=ref)
                tasks.append(task)
            if typ == 'split':
                for field in ('maxFrames', 'maxTotalOutputBytes'):
                    changed = {field: options[field]-1}
                    tasks.append(dict(task, name=task['name']+'-'+field, frames=[], error='limit',
                                      options=dict(options, **changed)))
                broken = bytearray(split)
                # Shorten just the final Alpha sample by one movie tick.
                add(broken, broken.rindex(b'tkhd') + 24, -1)
                add(broken, broken.rindex(b'mdhd') + 20, -2)
                offset = broken.rindex(b'stts')
                add(broken, offset + 8 + 8*read(broken, offset+8), -2)
                invalid = temp / f'unmatched{depth}.heic'
                invalid.write_bytes(broken)
                paths[invalid.name] = invalid
                tasks.append(dict(task, name=invalid.stem, file=invalid.name, frames=[], error='invalid'))
    return tasks, paths


def mab(bits, lab, affine):
    """ICC.1 v4. Arrange stages in reverse order with non-cubic 7×9×11 CLUT."""
    profile = lut_profile(bits, lab)[:176]
    profile[8:12] = bytes([4, 0x30, 0, 0])
    tag = bytearray(b'mAB ' + bytes(4) + bytes([3, 3]) + bytes(22))

    def stage(index):
        tag.extend(bytes(-len(tag) % 4))
        tag[12+index*4:16+index*4] = word(len(tag))

    identity = b'curv' + bytes(8)
    stage(0)
    tag += identity + b'curv' + bytes(4) + pack('>IHHH', 3, 0, 32768, 65535) + bytes(2) + identity
    if affine:
        stage(1)
        coefficients = (.944, .02, .01, .01, .982, .005, .025, .02, .945, .002, .001, .001)
        tag += pack('>12i', *(round(v * 65536) for v in coefficients))
        stage(2)
        tag += (b'curv' + bytes(4) + pack('>IHH', 1, 246, 0)) * 3
    stage(3)
    dims = (7, 9, 11)
    tag += bytes(dims) + bytes(13) + bytes([bits//8, 0, 0, 0])
    for r, g, b in product(*([i/(n-1) for i in range(n)] for n in dims)):
        xyz = (.42*r+.39*g+.1542*b, .25*r+.65*g+.10*b, .035*r+.12*g+.6699*b)
        if lab:
            def f(v):
                return v ** (1/3) if v > (6/29)**3 else ((29/3)**3*v+16)/116
            x, y, z = [f(v / white) for v, white in zip(xyz, (.9642, 1, .8249))]
            values = ((116*y-16)/100, (500*(x-y)+128)/255, (200*(y-z)+128)/255)
        else:
            values = [v*32768/65535 for v in xyz]
        for value in values:
            tag += round(((1 << bits)-1)*value).to_bytes(bits//8, 'big')
    stage(4)
    tag += (b'para' + bytes(8) + word(round(2.2*65536))) * 3
    profile[152:156] = word(len(tag))
    profile.extend(tag)
    profile[:4] = word(len(profile))
    return profile


def profiles(args, temp):
    cases = {}
    for bits, lab, affine in product((8, 16), (False, True), (False, True)):
        name = f"mab{bits}-{'lab' if lab else 'xyz'}" + ('-affine' if affine else '')
        cases[name] = mab(bits, lab, affine)
    return profile_tasks(args, temp, cases)


def profile_tasks(args, temp, cases):
    tasks, paths = [], {}
    for name, profile in cases.items():
        path = temp / (name+'.heic')
        path.write_bytes(set_profile((args.fixtures/'vfr8.heic').read_bytes(), profile))
        w, h, raw = reference(args.reference, path)
        managed = managed_icc(path, w, h, raw)
        ref = temp / (name+'.rgba')
        ref.write_bytes(managed)
        paths[path.name], paths[ref.name] = path, ref
        options = dict(maxMemoryBytes=64*MIB, maxOutputBytes=w*h*4, colorSpace='srgb')
        tasks.append(dict(name=name, file=path.name, options=options, movie=False, error=None,
                          frames=[expected(w, h, managed)], reference=ref.name))
    return tasks, paths


def measure(page, task, browser_process, callback=None):
    """Linux sampled RSS, excluding the harness and Playwright driver.

    VmHWM is a per-process lifetime maximum. RSS sums are simultaneous
    samples, never a sum of historical high water marks.
    """
    import psutil
    from threading import Event, Thread

    peak = [0, 0, 0, 0]
    errors = []
    stop = Event()

    def sample():
        rss = 0
        for proc in [browser_process, *browser_process.children(recursive=True)]:
            try:
                usage = Path(f'/proc/{proc.pid}/status').read_text().splitlines()
            except (FileNotFoundError, ProcessLookupError):
                continue
            stats = {line[:5]: int(line.split()[1])*1024 for line in usage
                     if line.startswith(('VmRSS:', 'VmHWM:'))}
            if 'VmHWM' in stats:
                rss += stats['VmRSS']
                if proc == browser_process:
                    peak[0] = max(peak[0], stats['VmHWM'])
                peak[1] = max(peak[1], stats['VmHWM'])
        peak[2] = max(peak[2], rss)
        peak[3] += 1
        return rss

    def sampler():
        try:
            while not stop.wait(.005):
                sample()
        except Exception as error:
            errors.append(error)

    resident = sample()
    thread = Thread(target=sampler)
    thread.start()
    try:
        result = (callback or evaluate)(page, task)
    finally:
        stop.set()
        thread.join()
    if errors:
        raise errors[0]
    sample()
    require(all(peak) and peak[3] > 2 and psutil.pid_exists(browser_process.pid),
            'browser RSS unavailable or too few observations')
    return result, [resident, *peak]


def evaluate(page, task):
    return page.evaluate('async t => (await import("./web_application.mjs")).run(t)', task)


def browser_runs(args, tasks, paths, memory):
    import psutil
    from playwright.sync_api import sync_playwright
    from webcodecs import local_page
    assets = {'': '<!doctype html><title>HEIC display</title><canvas></canvas>',
              'web_application.mjs': Path(__file__).with_name('web_application.mjs'),
              'heif_software.wasm': args.work / 'heif_software.wasm',
              'webcodecs.mjs': args.work / 'webcodecs.mjs', **paths}
    isolated = {'grid48', 'sequence24-source', 'mab16-lab-affine', 'split10-fragmented'}
    if args.edited:
        isolated.update(('switch-fragmented', 'edits-prem-fragmented', 'mpet-lab-clut'))
    with sync_playwright() as pw:
        for name in ('chromium', 'firefox'):
            def launch():
                return (pw.chromium.launch(executable_path=args.chromium)
                        if name == 'chromium' else pw.firefox.launch())

            results = {}
            with launch() as browser:
                page = local_page(browser, assets)
                version = browser.version
                for task in tasks:
                    key = task['name']
                    if key not in isolated:
                        print(name, key, flush=True)
                        results[key] = evaluate(page, task)
            for task in tasks:
                key = task['name']
                if key not in isolated:
                    continue
                print(name, key, 'fresh browser', flush=True)
                harness = psutil.Process()
                prior = {p.pid for p in harness.children(recursive=True)}
                with launch() as browser:
                    page = local_page(browser, assets)
                    roots = [p for p in harness.children(recursive=True)
                             if p.pid not in prior and p.ppid() in prior and p.name().startswith(name)]
                    require(len(roots) == 1, 'expected one fresh browser process')
                    result, usage = measure(page, task, roots[0])
                    results[key] = result
                    linear = max(r['memoryBytes'] for r in result['frames'])
                    memory.append([name, version, key, len(result['frames']), linear, *usage])
            yield name, version, [results[t['name']] for t in tasks]


def legacy_node(args, usage, details):
    """Keep the P18 contract and separately pin P19's exact per-frame memory observations."""
    output = []
    for table, kind, data in [('web-cases', 'case', usage), ('web-intervals', 'frame', details)]:
        with (ROOT/'docs/p18'/f'{table}.csv').open(encoding='utf-8', newline='') as f:
            reader = csv.DictReader(f)
            fields = reader.fieldnames
            baseline = [row for row in reader if row['runtime'] == 'node']
        for old, values in zip(baseline, data, strict=True):
            new = dict(zip(fields, map(str, values), strict=True))
            for key in fields:
                if key not in ('first_ms', 'version', 'linear_bytes'):
                    require(new[key] == old[key], f"{table} {old['case']} {old.get('frame', '')} {key}")
            before, after = old['linear_bytes'], new['linear_bytes']
            require(bool(before) == bool(after), 'missing linear memory observation')
            delta = int(after) - int(before) if before else ''
            output.append([kind, *(new.get(k, '') for k in (
                'case', 'status', 'frames', 'frame', 'width', 'height', 'timestamp_us',
                'duration_us', 'sha256', 'reference_sha256', 'changed_bytes', 'max_error')),
                before, after, delta])
    save(args.work, 'web-legacy-node', 'kind case status frames frame width height timestamp_us '
         'duration_us sha256 reference_sha256 changed_bytes max_error p18_linear_bytes '
         'linear_bytes delta_bytes', output, False)
    if args.check:
        file = 'web-legacy-node.csv'
        require((args.work/file).read_bytes() == (ROOT/'docs/p19'/file).read_bytes(),
                'P19 Node regression changed, including exact per-frame and peak memory')


def apply_linear_changes(rows):
    # A change in when Wasm grows by one page. Per-case peaks are unchanged.
    indexed = {(r['runtime'], r['case'], r['frame']): r for r in rows}
    require(len(indexed) == len(rows), 'duplicate frame identity in P19 baseline')
    with (ROOT / 'docs/p20/web-linear.csv').open(encoding='utf-8', newline='') as stream:
        for entry in csv.DictReader(stream):
            key = entry['runtime'], entry['case'], entry['frame']
            before = indexed.pop(key)
            require(before['linear_bytes'] == entry['p19_linear_bytes'], f'stale memory change {key}')
            before['linear_bytes'] = entry['linear_bytes']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/webcodecs')
    parser.add_argument('--reference', type=Path, default=WORK / 'bin/reference')
    parser.add_argument('--movie-reference', type=Path)
    parser.add_argument('--writer', type=Path, default=ROOT / 'target/sequence-interop/rust')
    parser.add_argument('--fragment', type=Path)
    parser.add_argument('--fixtures', type=Path)
    parser.add_argument('--data', type=Path, default=WORK / 'data')
    parser.add_argument('--chromium', default=os.getenv('CHROMIUM'))
    parser.add_argument('--check', action='store_true')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--edited', action='store_true', help='P19 edited and ICC D2B cases')
    mode.add_argument('--legacy-node', action='store_true', help='P18 Node cases against P19 memory')
    args = parser.parse_args()
    args.fixtures = args.fixtures or args.work / 'fixtures'
    args.fragment = args.fragment or args.work / 'web_fragment'
    args.movie_reference = args.movie_reference or args.work / 'web_animation'
    memory, details, usage = [], [], []
    with tempfile.TemporaryDirectory(dir=args.work) as directory:
        temp = Path(directory)
        if args.edited:
            from web_edited import edited_tasks, color_tasks, public_animation
            tasks, paths = edited_tasks(args, temp)
            generators = (color_tasks, public_animation)
        else:
            tasks, paths = animation(args, temp)
            generators = (profiles, prepare_tasks)
        for generator in generators:
            extra, files = generator(args, temp)
            paths.update(files)
            tasks.extend(t for t in extra if generator != prepare_tasks or
                         t['name'] in ('grid48', 'sequence24-source'))
        for task in tasks:
            task.update(trial=1, measureUsage=True)
        name, version, results = next(runtimes(args, tasks, paths))
        record(name, version, tasks, results, details, usage)
        baseline = [r['frames'] for r in results]
        print(name, len(tasks), 'cases', sum(map(len, baseline)), 'frames', flush=True)
        if args.legacy_node:
            return legacy_node(args, usage, details)
        for name, version, results in browser_runs(args, tasks, paths, memory):
            record(name, version, tasks, results, details, usage)
            require([r['frames'] for r in results] == baseline, name+' differs from Node.js')
            print(name, len(tasks), 'cases', sum(map(len, baseline)), 'frames', flush=True)
    save(args.work, 'web-memory', 'runtime version case frames linear_bytes initial_tree_rss_bytes '
         'browser_parent_hwm_bytes largest_process_hwm_bytes sampled_tree_peak_bytes observations',
         memory, False)
    save(args.work, 'web-intervals', 'runtime version case color requested_track frame width height '
         'timestamp_us duration_us linear_bytes sha256 reference_sha256 changed_bytes max_error',
         details, False)
    save(args.work, 'web-cases', 'runtime version case trial status frames memory_cap output_cap '
         'frame_cap total_cap reuse buffers linear_bytes rgba_bytes first_ms', usage, False)

    if args.check:
        for file in ('web-intervals.csv', 'web-cases.csv'):
            def stable_rows(root):
                with (root / file).open(encoding='utf-8', newline='') as stream:
                    return [{k: v for k, v in row.items() if k not in ('first_ms', 'version')}
                            for row in csv.DictReader(stream)]
            baseline = stable_rows(ROOT/('docs/p19' if args.edited else 'docs/p18'))
            if args.edited and file == 'web-intervals.csv':
                apply_linear_changes(baseline)
            require(stable_rows(args.work) == baseline, file+' changed')


if __name__ == '__main__':
    main()
