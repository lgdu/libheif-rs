#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare AVIF coverage and depth with libheif, pinned libavif and Chromium."""
import argparse
import base64
import csv
from fractions import Fraction
from hashlib import sha256
import io
import json
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

from playwright.sync_api import sync_playwright

from interop import ROOT, require, run
from players import HERE, get

sys.path.insert(0, str(ROOT/'benchmarks/avif-gain'))
import selection

BASELINE = ROOT/'docs/sequence-legacy-alpha.csv'
CONTROLS = BASELINE.with_name('sequence-legacy-controls.csv')
DEPTH = 'tests/data/colors-animated-8bpc-depth-exif-xmp.avif'

# Read back the alpha bytes of each decoded frame. Canvas RGB involves
# color conversion and premultiplication and is not a native YUV oracle.
CANVAS = """async encoded => {
    const decoder = new ImageDecoder({
        type: 'image/avif', preferAnimation: true,
        data: Uint8Array.from(atob(encoded), c => c.charCodeAt(0))
    });
    await decoder.tracks.ready;
    const track = decoder.tracks.selectedTrack;
    const rows = [];
    for (let i = 0; i < track.frameCount; i++) {
        const {image} = await decoder.decode({frameIndex: i});
        const w = image.displayWidth, h = image.displayHeight;
        const ctx = new OffscreenCanvas(w, h).getContext('2d', {willReadFrequently: true});
        ctx.drawImage(image, 0, 0);
        const rgba = ctx.getImageData(0, 0, w, h).data;
        const mask = new Uint8Array(w*h);
        for (let j = 0; j < mask.length; j++) mask[j] = rgba[4*j+3];
        const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', mask));
        rows.push([w, h, image.timestamp, image.duration,
                   Array.from(hash, x => x.toString(16).padStart(2, '0')).join('')]);
        image.close();
    }
    decoder.close();
    return rows;
}"""


def digest(data):
    return sha256(data).hexdigest()


def header(stream):
    return tuple(map(int, stream.readline().split()))


def original(work, path, role):
    cmd = [work/'reference', 'player-read', 'avif', path, 8, int(role in ('alpha', 'legacy')), 1, 0]
    if role == 'legacy':
        result = subprocess.run(list(map(str, cmd)), capture_output=True, timeout=30)
        require(result.returncode == 1 and result.stderr.strip() == b'missing decoded Alpha',
                'legacy Alpha behavior changed in libheif')
        cmd[5] = 0
    color = io.BytesIO(run(*cmd).stdout)
    depth = io.BytesIO(run(work/'reference', 'public-depth', 'avif', path, 8).stdout
                       if role == 'depth' else b'')
    return color, depth


def canvas_frames(page, path):
    return page.evaluate(CANVAS, base64.b64encode(path.read_bytes()).decode())


def compare(work, reader, page, path, role):
    def decode(threads):
        return run(work/'rust', 'legacy-read', 'avif', path, threads).stdout

    data = decode(1)
    require(data == decode(4), 'thread or frame delay mismatch')
    rust = io.BytesIO(data)
    w, h, clock, count, legacy, alpha, depth = header(rust)
    require((legacy, alpha, depth) == (role == 'legacy', role in ('alpha', 'legacy'), role == 'depth'),
            'misclassified track')
    ref, z = original(work, path, role)
    x, y, _, scale, _ = header(ref)
    require((x, y) == (w, h), 'libheif size')
    avif = io.BytesIO(run(reader, 'sequence', path).stdout)
    length, hz, total, _ = header(avif)
    browser = canvas_frames(page, path)
    require(count == length == len(browser), 'frame count')
    pixels = w*h
    size = pixels+2*((w+1)//2)*((h+1)//2)
    end = 0
    for i, (bw, bh, us, du, canvas) in enumerate(browser):
        pts, dt = header(rust)
        require(pts == end and dt > 0, 'Rust timing')
        end += dt
        yuv = rust.read(size)
        plane = rust.read(pixels) if alpha or depth else b''
        full = rust.read(pixels) if alpha else b''
        require(len(yuv) == size and len(plane) == pixels*(alpha+depth) and
                len(full) == pixels*alpha, 'short Rust output')
        ref_dt, = struct.unpack('<I', ref.read(4))
        require(ref_dt*clock == dt*scale and ref.read(size) == yuv, 'libheif color or duration')
        if role == 'alpha':
            require(ref.read(pixels) == plane, 'libheif native Alpha')
        if depth:
            require(header(z) == (w, h, 8) and z.read(pixels) == plane, 'libheif depth')
        ts, duration, *fmt = header(avif)
        require(fmt == [w, h, 8, 1, 8*alpha, 0] and ts*clock == pts*hz and duration*clock == dt*hz,
                'libavif layout or timing')
        require(avif.read(size) == yuv and avif.read(len(full)) == full, 'libavif YUV or full Alpha')
        require((bw, bh) == (w, h) and abs(us-Fraction(pts*10**6, clock)) <= 1
                and abs(du-Fraction(dt*10**6, clock)) <= 1, 'Chromium size or timing')
        require(canvas == digest(plane if alpha else b'\xff'*pixels), 'Chromium coverage')
        yield [path.name, role, i, w, h, clock, pts, dt, 'reject' if legacy else 'exact',
               'exact', 4, 'color-only' if legacy else 'exact',
               'full-alpha' if alpha else 'no-alpha', 'native-alpha' if alpha else 'opaque',
               digest(yuv), digest(plane) if plane else '', digest(full) if alpha else '', canvas]
    require(total*clock == end*hz and not any(s.read(1) for s in (rust, ref, z, avif)),
            'trailing data or duration')
    print(path.name, role, count, flush=True)


def paired_controls(work, tmp, reader, page, alpha, depth):
    # The originals have already passed per-frame verification. Use their
    # full outputs (including timestamps) as independent classification keys.
    def classify(decode, no_alpha):
        transparent = decode(alpha)
        opaque = decode(depth)
        require(transparent != opaque, 'control decoder did not distinguish typed inputs')

        def identify(path):
            actual = decode(path)
            require(actual == transparent or actual == opaque, 'unexpected control output')
            return 'alpha' if actual == transparent else no_alpha

        return identify

    libavif = classify(lambda path: run(reader, 'sequence', path).stdout, 'color-only')
    chromium = classify(lambda path: canvas_frames(page, path), 'opaque')
    color = original(work, depth, 'depth')[0].getvalue()
    # These pinned originals differ only in the two role declarations.
    # Mutate only a verified handler and box header, preserving every packet.
    a, z = alpha.read_bytes(), depth.read_bytes()
    require(a.count(b'auxiliary:alpha') == 2 and
            a.replace(b'auxiliary:alpha', b'auxiliary:depth') == z, 'control sources changed')
    for role, src in [('alpha', a), ('depth', z)]:
        require(src.count(b'auxv') == src.count(b'auxi\0') == 1, 'ambiguous control marker')
        for pict, untyped in [(False, True), (True, False), (True, True)]:
            modified = src.replace(b'auxv', b'pict') if pict else src
            if untyped:
                modified = modified.replace(b'auxi\0', b'free\0')
            file = tmp/'control.avif'
            file.write_bytes(modified)
            cmd = [work/'rust', 'legacy-read', 'avif', file, 1]
            accepted = role == 'alpha' and pict and untyped
            if accepted:
                # The reader checks strict rejection. Compare against the
                # original's timing, color, native and expanded masks.
                compatible = run(*cmd).stdout
                standard = run(work/'rust', 'legacy-read', 'avif', alpha, 1).stdout
                h, frames = compatible.split(b'\n', 1)
                require(h.endswith(b' 1 1 0') and frames == standard.split(b'\n', 1)[1],
                        'legacy coverage differs from typed source')
            else:
                result = subprocess.run(list(map(str, cmd)), capture_output=True, timeout=30)
                require(result.returncode == 1 and not result.stdout and
                        b'Container(' in result.stderr, 'ambiguous control was accepted')
            # Request Alpha explicitly before verifying the color-only fallback.
            require(original(work, file, 'legacy')[0].getvalue() == color,
                    'libheif control color or timing')
            yield [role, 'pict' if pict else 'auxv', 'absent' if untyped else role,
                   digest(modified), 'alpha' if accepted else 'rejected', 'color-only',
                   libavif(file), chromium(file)]
    print('Paired controls: one validated legacy Alpha, five rejected layouts', flush=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--data', type=Path, required=True, help='P10.18 player samples')
    ap.add_argument('--avif-data', type=Path, help='optional local AOMedia official data root')
    ap.add_argument('--archive', type=Path, help='pinned libavif tarball for offline builds')
    ap.add_argument('--chromium', default='/usr/bin/chromium')
    ap.add_argument('--fetch', action='store_true', help='fetch missing samples')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    args.data.mkdir(parents=True, exist_ok=True)
    with (HERE/'player-samples.csv').open() as f:
        files = [(get(r, args.data, args.fetch), r['layout'])
                 for r in csv.DictReader(f) if r['file'].endswith('.avif')]
    group = json.loads((ROOT/'benchmarks/avif-gain/official.json').read_text())['libavif']
    alpha = next(path for path, _ in files if path.name.startswith('colors-animated-8bpc-alpha'))
    # The two controls have equal size and differ only in two role declarations.
    folder = (args.avif_data/'libavif'/DEPTH).parent if args.avif_data else args.data
    if args.fetch:
        folder.mkdir(parents=True, exist_ok=True)
    depth = get({'file': Path(DEPTH).name, 'bytes': alpha.stat().st_size,
                 'url': f"https://raw.githubusercontent.com/AOMediaCodec/libavif/{group['rev']}/{DEPTH}",
                 'sha256': group['samples'][DEPTH]}, folder, args.fetch)
    files.append((depth, 'depth'))
    output = io.StringIO()
    table = csv.writer(output, lineterminator='\n')
    table.writerow('source role frame width height timescale pts duration strict rust seeks '
                   'libheif libavif chromium yuv_sha256 native_aux_sha256 full_alpha_sha256 '
                   'canvas_alpha_sha256'.split())
    controls = io.StringIO()
    cases = csv.writer(controls, lineterminator='\n')
    cases.writerow('still_auxC handler auxi sha256 rust_compat libheif libavif chromium'.split())
    with TemporaryDirectory(dir=args.work) as tmp, sync_playwright() as pw:
        reader = selection.build(Path(tmp), args.archive, group['rev'])
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True)
        print('Chromium', browser.version, flush=True)
        page = browser.new_page(offline=True)
        # A local, empty secure context for WebCodecs. No network or image upload.
        page.route('https://test.invalid/**', lambda route: route.fulfill(
            status=200, content_type='text/html', body='<!DOCTYPE html><meta charset=utf-8>'))
        page.goto('https://test.invalid/')
        for path, role in files:
            table.writerows(compare(args.work, reader, page, path, role))
        cases.writerows(paired_controls(args.work, Path(tmp), reader, page, alpha, depth))
        browser.close()
    for baseline, report in [(BASELINE, output), (CONTROLS, controls)]:
        result = report.getvalue().encode()
        (args.work/baseline.name).write_bytes(result)
        if args.check:
            require(result == baseline.read_bytes(), f'{baseline.name} changed')


if __name__ == '__main__':
    main()
