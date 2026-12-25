#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check automatic coverage and single-stream playback on full public animations."""
import argparse
import csv
import io
from pathlib import Path
from tempfile import TemporaryDirectory

from playwright.sync_api import sync_playwright

from interop import ROOT, require
from joint import PREVIEW, digest, native, preview
from players import HERE, get


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--data', type=Path, required=True)
    ap.add_argument('--preview', type=Path, default=ROOT/'target/release/examples/alpha_playback')
    ap.add_argument('--chromium', default='/usr/bin/chromium')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    buf = io.StringIO()
    writer = csv.writer(buf, lineterminator='\n')
    writer.writerow(PREVIEW.split())
    with sync_playwright() as pw, (HERE/'player-samples.csv').open() as manifest:
        browser = pw.chromium.launch(executable_path=args.chromium, headless=True)
        page = browser.new_page(offline=True)
        page.route('https://test.invalid/**', lambda route: route.fulfill(
            status=200, content_type='text/html', body='<!doctype html><meta charset=utf-8>'))
        page.goto('https://test.invalid/')
        for row in csv.DictReader(manifest):
            if row['file'] not in ('alpha_video.avif', 'anim.heic'):
                continue
            file = get(row, args.data, False)
            info, source = native(args.work, file, 1)
            actual, frames = native(args.work, file, 4, True)
            require(info == actual and info[2:4] == (1, 0), 'unexpected coverage')
            if file.suffix == '.avif':
                # Netflix coverage is limited range. Validate both the native codes
                # and the expansion against the libavif differential run.
                with (ROOT/'docs/avif-sequence.csv').open() as f:
                    oracle = [r for r in csv.DictReader(f) if r['repository'] == 'av1-avif'
                              and r['clip'] == 'alpha-video']
                require([digest(p[1]) for p, _, _ in source] ==
                        [r['alpha_sha256'] for r in oracle], 'AVIF coverage codes')
                masks = [(r['expanded_alpha_sha256'], t, d) for r, (_, t, d) in zip(oracle, source)]
            else:
                masks = [(digest(p[1]), t, d) for p, t, d in source]
            require([(digest(p[0][3::4]), t, d) for p, t, d in frames] == masks, 'source alpha')
            with TemporaryDirectory(dir=args.work) as tmp:
                result = preview(args, page, Path(tmp), file, file.name, file.suffix[1:],
                                 info, frames, masks)
                print(*result, flush=True)
                writer.writerow(result)
        browser.close()
    name = 'sequence-preview-public.csv'
    data = buf.getvalue().encode()
    (args.work/name).write_bytes(data)
    if args.check:
        require(data == (ROOT/'docs'/name).read_bytes(), name+' changed')


if __name__ == '__main__':
    main()
