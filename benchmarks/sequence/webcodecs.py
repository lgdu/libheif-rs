# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run HEVC WebCodecs in actual browsers, serving only local test inputs."""

import argparse
import json
import os
from pathlib import Path
from playwright.sync_api import sync_playwright
from profiles import ROOT, save
from web_oracle import oracle_js
from web_public import WORK, demux, manifest, prepare

HERE = Path(__file__).resolve().parent
URL = 'http://localhost:8419/'
PROFILES = ('chromium', 'firefox', 'firefox-h265')
FIELDS = 'hardwareAcceleration codec status outcome frames source format oracle metric samples absolute max inputMetric inputAbsolute inputMax'


def local_page(browser, assets):
    page = browser.new_page()

    def route(request):
        key = request.request.url.removeprefix(URL)
        if key not in assets:
            return request.abort()
        body = assets[key]
        if isinstance(body, Path):
            body = body.read_bytes()
        mime = 'text/javascript' if key.endswith('.mjs') else 'application/octet-stream'
        request.fulfill(body=body, content_type=mime if key else 'text/html')

    page.route('**/*', route)
    page.on('console', lambda m: print(m.text, flush=True) if m.type == 'warning' else None)
    page.goto(URL)
    return page


def public_run(browser, assets, args):
    files = prepare(manifest(), args.data, fetch=False)
    rows = demux(args.work, files)
    tasks = []
    for i, (row, (_, path)) in enumerate(zip(rows, files, strict=True)):
        if row['status'] != 'demuxed':
            continue
        file = f'public-{i}.heic'
        assets[file] = path
        tasks.append(
            (
                row,
                dict(
                    file=file,
                    movie=row['category'] == 'sequence',
                    width=row['width'],
                    height=row['height'],
                    chunks=row['chunks'],
                ),
            )
        )
    page = local_page(browser, assets)
    output = []
    for row, case in tasks:
        result = page.evaluate('async c => (await import("./web_run.mjs")).publicFile(c)', case)
        print(row['path'], result, flush=True)
        output.append([row['source'], row['path'], browser.version, row['crop'], *result])
    save(
        args.work,
        'web-playback',
        'source path firefox_h265 crop status outcome frames format oracle',
        output,
        args.check,
    )
    page.close()


def measure(browser, profile, assets, cases):
    page = local_page(browser, assets)
    for case in cases:
        results = page.evaluate('async c => (await import("./web_run.mjs")).run(c)', case)
        print(
            profile,
            case['name'],
            [(r['status'], r['outcome'], r['frames'], r['oracle']) for r in results],
            flush=True,
        )
        for r in results:
            yield [
                profile,
                browser.version,
                case['name'],
                case['kind'],
                case['depth'],
                len(case['frames']),
                *(r[k] for k in FIELDS.split()),
            ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/webcodecs')
    parser.add_argument('--libheif', type=Path, default=ROOT / 'target/libheif-bench/libheif-1.23.7')
    parser.add_argument(
        '--public', action='store_true', help='also test cached public HEIC in Firefox with H.265 enabled'
    )
    parser.add_argument('--data', type=Path, default=WORK / 'data')
    parser.add_argument('--chromium', default=os.getenv('CHROMIUM'))
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--memory-only', action='store_true', help='probe and measure a fresh native session')
    args = parser.parse_args()
    assets = {
        '': '<!doctype html><title>Local HEIC conformance</title>',
        'oracle.mjs': oracle_js(args.libheif),
    }
    for name in ['web_run.mjs', 'web_pixels.mjs']:
        assets[name] = HERE / name
    for name in ['webcodecs.mjs', 'heif_webcodecs.wasm']:
        assets[name] = args.work / name
    fixtures = args.work / 'fixtures'
    cases = json.loads((fixtures / 'manifest.json').read_text(encoding='utf-8'))
    for case in cases:
        for field in ['file', 'reference']:
            key = case[field]
            if Path(key).name != key:
                raise ValueError('fixture outside input directory')
            assets[key] = fixtures / key
    rows = []
    with sync_playwright() as pw:
        if args.memory_only:
            from web_edited import native_usage
            case = next(c for c in cases if c['name'] == 'sequence24')
            usage = [native_usage(pw, profile, assets, args, case) for profile in PROFILES]
            save(args.work, 'web-native-memory',
                 'runtime version case status outcome frames format initial_tree_rss_bytes '
                 'browser_parent_hwm_bytes largest_process_hwm_bytes sampled_tree_peak_bytes observations',
                 usage, False)
            return
        for profile in PROFILES:
            if profile == 'chromium':
                browser = pw.chromium.launch(executable_path=args.chromium)
            else:
                prefs = {'dom.media.webcodecs.h265.enabled': True} if profile == 'firefox-h265' else {}
                browser = pw.firefox.launch(firefox_user_prefs=prefs)
            try:
                rows.extend(measure(browser, profile, assets, cases))
                if args.public and profile == 'firefox-h265':
                    public_run(browser, assets, args)
            finally:
                browser.close()
    save(args.work, 'webcodecs', 'browser version case kind depth expected ' + FIELDS, rows, args.check)


if __name__ == '__main__':
    main()
