# SPDX-License-Identifier: LGPL-3.0-or-later
"""Synthetic asynchronous HEIC edits with real HEVC description changes."""
from itertools import accumulate, product
import json
from struct import pack

from interop import DURATIONS, require, run
from web_display import MIB, movie_frames
from web_tracks import add, lut_profile, prem, read, word


def box(kind, payload):
    return word(8 + len(payload)) + kind + payload


def mixed_tracks(first, second):
    """Splice two HEVC sources on IDR number two, one sample per chunk."""
    start = first.index(b'moov') - 4
    shift = start - (second.index(b'mdat')-4)
    extra = second[second.index(b'mdat')-4:second.index(b'moov')-4]
    tracks = []
    for i in (0, 1):
        def track(file):
            pos = (file.index if i == 0 else file.rindex)(b'trak')-4
            return bytearray(file[pos:pos+read(file, pos)])

        a, b = track(first), track(second)
        for t in [a, b]:
            require(read(t, t.index(b'stss') + 16) == 7, 'expected sync sample seven')
        for name in (b'stco', b'stsz'):
            h = 4 if name == b'stsz' else 0
            u, v = a.index(name)+8+h, b.index(name)+8+h
            require(6 < read(a, u) == read(b, v), 'expected matching tables')
            for j in range(7, read(a, u)+1):
                a[u+4*j:u+4*j+4] = word(read(b, v+4*j) + (shift if not h else 0))
        u = a.index(b'stsc')
        require(read(a, u-4) == 28 and read(a, u+16) == 1, 'one sample per chunk')
        a[u+8:u+12] = word(2)
        a[u+24:u+24] = word(7) + word(1) + word(2)
        add(a, u-4, 12)
        u = a.index(b'stsd')
        v = b.index(b'stsd')
        description = b[v+12:v+read(b, v-4)-4]
        end = u + read(a, u-4) - 4
        a[u+8:u+12] = word(2)
        a[end:end] = description
        add(a, u-4, len(description))
        for name in (b'trak', b'mdia', b'minf', b'stbl'):
            add(a, a.index(name)-4, 12+len(description))
        tracks.append(a)
    movie = first[start+8:first.index(b'trak')-4] + tracks[0] + tracks[1]
    return first[:start] + extra + box(b'moov', movie)


# (movie duration in ms, starting media ms, signed integer playback rate)
# Movie time totals 334 ms and the two clock rates differ by a factor of two.
PROGRAM = [(11, -1, 1), (70, 23, 2), (30, 211, 0), (80, 254, -1),
           (13, -1, 1), (130, 204, 1)]


def edits(source, mismatch=False):
    data = bytearray(source)
    for aux in (True, False):
        at = data.rindex if aux else data.index
        program = list(PROGRAM)
        if mismatch and aux:
            program[:2] = [(10, -1, 1), (71, 23, 2)]
        entries = b''.join(pack('>Iii', dt, t * (2 if aux and t >= 0 else 1), rate << 16)
                           for dt, t, rate in program)
        edit = box(b'edts', box(b'elst', bytes(4)+word(len(program))+entries))
        pos = at(b'mdia') - 4
        data[pos:pos] = edit
        add(data, at(b'trak')-4, len(edit))
        add(data, at(b'moov')-4, len(edit))
    return data


def project(source):
    """Intersect media intervals in integer microseconds, independent of Rust's edit map."""
    result = []
    begin = 0
    times = sorted(source) + [sum(DURATIONS)]
    for duration, t, rate in PROGRAM:
        end = begin + duration * 1000
        if t >= 0:
            for low, high in zip(times, times[1:]):
                if rate:
                    a, b = sorted(begin+(u-t)*1000//rate for u in (low, high))
                    if max(a, begin) < min(b, end):
                        result.append((max(a, begin), min(b, end), source[low]))
                elif low <= t < high:
                    result.append((begin, end, source[low]))
        begin = end
    require(begin == sum(DURATIONS)*1000, 'movie length')
    return sorted(result)


def edited_tasks(args, temp):
    from web_intervals import independent, join, source
    times = (21, 21, 35, 40, 60, 31, 15, 27, 13, 40, 31)
    inputs, rgb, alpha = [], {}, {}
    for depth in (8, 10):
        base, pixels = source(args, temp, depth, DURATIONS, f'base{depth}')
        aux, mask = source(args, temp, depth, times, f'aux{depth}')
        inputs.append(independent(base, aux))
        for lane, values, durations in [(rgb, pixels, DURATIONS), (alpha, mask, times)]:
            for idx, pts in enumerate(accumulate(durations, initial=0)):
                if idx < len(durations) and (idx < 6) == (depth == 8):
                    lane[pts] = values[pts]
    mixed = mixed_tracks(*inputs)
    tasks, paths = [], {}
    for premultiplied in (False, True):
        ref = join(rgb, alpha, premultiplied)
        rgba = {frame['timestamp']//1000: frame for frame in ref}
        # Keep edit boundaries even when they select the same source twice.
        edited = [dict(frame, timestamp=a, duration=b-a) for a, b, frame in project(rgba)]
        data = prem(bytearray(mixed)) if premultiplied else mixed
        for kind, payload, frames in [('switch', data, ref), ('edits', edits(data), edited)]:
            name = kind + ('-prem' if premultiplied else '')
            path = temp / (name+'.heic')
            path.write_bytes(payload)
            fragmented = temp / (name+'-fragmented.heic')
            run(args.fragment, path, fragmented)
            for file in (path, fragmented):
                paths[file.name] = file
                options = dict(maxMemoryBytes=64*MIB, maxOutputBytes=16384, colorSpace='source',
                               maxFrames=len(frames), maxTotalOutputBytes=len(frames)*16384,
                               reuseOutput=file == fragmented)
                task = dict(name=file.stem, file=file.name, options=options, movie=True, error=None,
                            ids=[1], transparent=True, frames=frames)
                tasks.append(task)
            if kind == 'edits':
                for field in ('maxFrames', 'maxTotalOutputBytes'):
                    opts = dict(options, **{field: options[field]-1})
                    tasks.append(dict(task, name=name+'-'+field, options=opts, frames=[], error='limit'))
        invalid = temp / (name+'-mismatch.heic')
        invalid.write_bytes(edits(data, mismatch=True))
        paths[invalid.name] = invalid
        tasks.append(dict(task, name=invalid.stem, file=invalid.name, frames=[], error='invalid'))
    return tasks, paths


def mpet(lab, use_grid):
    """ICC.1 v4.3 multiProcessElements, RGB device → physical XYZ or Lab."""
    header = bytes(4) + pack('>HH', 3, 3)
    curve = b'curf' + bytes(4) + pack('>HH', 1, 0)
    curve += b'parf' + bytes(8) + pack('>4f', 2.2, 1., 0., 0.)
    stages = [b'cvst' + header + (word(36) + word(len(curve)))*3 + curve]
    if use_grid:
        n = 9
        clut = bytearray(b'clut' + header + bytes([n]*3) + bytes(13))
        for r, g, b in product((i/(n-1) for i in range(n)), repeat=3):
            values = (.42*r+.39*g+.1542*b, .25*r+.65*g+.10*b, .035*r+.12*g+.6699*b)
            if lab:
                def f(v):
                    return v ** (1/3) if v > (6/29)**3 else ((29/3)**3*v+16)/116
                x, y, z = [f(v / white) for v, white in zip(values, (.9642, 1, .8249))]
                values = (116*y-16, 500*(x-y), 200*(y-z))
            clut += pack('>3f', *values)
        stages.append(clut)
    else:
        values = (.42, .39, .1542, .25, .65, .10, .035, .12, .6699, .004, .002, .001)
        if lab:
            values = (21., 67., 12., 62., -75., 13., 48., 29., -77., 0., 0., 0.)
        stages.append(b'matf' + header + pack('>12f', *values))
    tag = bytearray(b'mpet' + header + word(len(stages)) + bytes(len(stages)*8))
    for i, stage in enumerate(stages):
        tag[16+i*8:24+i*8] = word(len(tag)) + word(len(stage))
        tag += stage
    profile = lut_profile(16, lab)[:176]
    profile[8:12] = bytes([4, 0x30, 0, 0])
    profile[144:148] = b'D2B1'
    profile[152:156] = word(len(tag))
    profile.extend(tag)
    profile[:4] = word(len(profile))
    return profile


def color_tasks(args, temp):
    from web_intervals import profile_tasks
    profiles = {}
    for lab, grid in product((False, True), repeat=2):
        name = f"mpet-{'lab' if lab else 'xyz'}-{'clut' if grid else 'matrix'}"
        profiles[name] = mpet(lab, grid)
    return profile_tasks(args, temp, profiles)


def public_animation(args, _temp):
    cases = json.loads((args.fixtures/'manifest.json').read_text())
    case = next(c for c in cases if c['name'] == 'sequence24')
    path = args.fixtures / case['file']
    options = dict(colorSpace='source', maxMemoryBytes=64*MIB, maxOutputBytes=256*MIB)
    task = dict(name='sequence24-source', file=path.name, movie=True, options=options,
                error=None, frames=movie_frames(args.movie_reference, path, case))
    return [task], {path.name: path}


def native_usage(pw, profile, assets, args, case):
    """One native probe and, on support, one complete decode. No software fallback."""
    import psutil
    from web_intervals import measure
    from webcodecs import local_page

    def run_native(page, fixture):
        return page.evaluate("""async fixture => {
          const {createHeicReader} = await import('./webcodecs.mjs');
          const reader = await createHeicReader();
          const input = new Uint8Array(await (await fetch(fixture.file)).arrayBuffer());
          const options = {movie: true, hardwareAcceleration: 'no-preference'};
          const [{status}] = await reader.probe(input, options);
          if (status !== 'supported') return [status, 'probe-only', 0, ''];
          let format = '';
          const count = await reader.decode(input, {...options, onFrame(frame, index) {
            const tick = fixture.frames[index];
            if (frame.timestamp !== tick.timestamp || frame.duration !== tick.duration ||
                frame.width !== fixture.width || frame.height !== fixture.height ||
                index && frame.format !== format) throw Error('unexpected native output');
            format = frame.format;
          }});
          if (count !== fixture.frames.length) throw Error('incomplete native decode');
          return [status, 'decoded', count, format];
        }""", fixture)

    harness = psutil.Process()
    prior = {p.pid for p in harness.children(recursive=True)}
    prefs = {'dom.media.webcodecs.h265.enabled': True} if profile == 'firefox-h265' else {}
    browser = (pw.chromium.launch(executable_path=args.chromium)
               if profile == 'chromium' else pw.firefox.launch(firefox_user_prefs=prefs))
    with browser:
        page = local_page(browser, assets)
        roots = [p for p in harness.children(recursive=True) if p.pid not in prior
                 and p.ppid() in prior and p.name().startswith(profile.split('-')[0])]
        require(len(roots) == 1, 'expected one fresh browser process')
        result, usage = measure(page, case, roots[0], run_native)
        return [profile, browser.version, case['name'], *result, *usage]
