#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare the claimed HEVC configuration, actual frames and explicit recovery."""
import argparse
import csv
from hashlib import sha256
from pathlib import Path

from playwright.sync_api import sync_playwright
from web_public import ROOT, WORK, demux, manifest, prepare, require
from web_software import reference
from webcodecs import local_page, PROFILES


CHECK = """
async cases => {
  const {createHeicReader, createHeicStillDecoder} = await import('./webcodecs.mjs');
  const reader = await createHeicReader();
  const still = await createHeicStillDecoder();
  const rows = [];
  for (const c of cases) {
    const file = new Uint8Array(await (await fetch(c.name)).arrayBuffer());
    for (const hardwareAcceleration of ['no-preference', 'prefer-hardware', 'prefer-software']) {
      const options = { hardwareAcceleration };
      const [claim] = await reader.probe(file, options);
      const result = await reader.probeDecode(file, options);
      let retries = 0;
      const frame = await reader.decodeStill(file, { ...options, softwareFallback(input, opts) {
        retries++;
        return still(input, opts);
      } });
      if (frame.width !== c.width || frame.height !== c.height || !frame.data.length ||
          retries !== Number(frame.backend === 'wasm') ||
          result.frames !== Number(result.status === 'decoded') ||
          result.status !== (frame.nativeFailure ?? 'decoded'))
        throw new Error('unexpected backend outcome ' + c.name);
      const digest = await crypto.subtle.digest('SHA-256', frame.data);
      const hex = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, '0')).join('');
      if (frame.backend === 'wasm' && (frame.format !== 'RGBA' || hex !== c.sha))
        throw new Error('libheif RGBA mismatch ' + c.name);
      rows.push([c.name, hardwareAcceleration, claim.status, result.status, result.frames,
                 frame.backend, frame.format, hex, c.sha]);
    }
  }
  return rows;
}
"""


def run(args):
    files = prepare(manifest(), args.data, fetch=False)
    records = demux(args.work, files)
    assets = {'': '<!doctype html><title>HEIC probe</title>'}
    for name in ('heif_software.wasm', 'heif_webcodecs.wasm', 'webcodecs.mjs'):
        assets[name] = args.work / name
    tasks, selected = [], {}
    for i, (row, (_, file)) in enumerate(zip(records, files, strict=True)):
        if row['status'] != 'demuxed' or row['category'] != 'still':
            continue
        if row['chroma'] != 400 and row['path'] != 'examples/example.heic':
            continue
        name = f'sample-{i}.heic'
        width, height, rgba = reference(args.reference, file)
        tasks.append(dict(name=name, width=width, height=height, sha=sha256(rgba).hexdigest()))
        selected[name] = row
        assets[name] = file
    require(len(tasks) == 9, 'expected eight monochrome files and a color control')
    with sync_playwright() as pw:
        for profile in PROFILES:
            prefs = {'dom.media.webcodecs.h265.enabled': True} if profile == 'firefox-h265' else {}
            browser = (pw.chromium.launch(executable_path=args.chromium) if profile == 'chromium'
                       else pw.firefox.launch(firefox_user_prefs=prefs))
            with browser:
                page = local_page(browser, assets)
                results = page.evaluate(CHECK, tasks)
                for name, *values in results:
                    row = selected[name]
                    yield (profile, browser.version, row['source'], row['path'], row['chroma'],
                           row['depth'], row['crop'], *values)
                print(profile, browser.version, len(results), 'verified configuration and decode attempts')


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work', required=True, type=Path)
    ap.add_argument('--reference', type=Path, default=WORK/'bin/reference')
    ap.add_argument('--data', type=Path, default=WORK/'data')
    ap.add_argument('--chromium', default='/usr/bin/chromium')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    rows = list(run(args))
    output = args.work/'web-monochrome.csv'
    with output.open('w', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow(('runtime', 'version', 'source', 'path', 'chroma', 'depth', 'crop',
                         'preference', 'claim', 'actual', 'frames', 'backend', 'format',
                         'output_sha256', 'reference_rgba_sha256'))
        writer.writerows(rows)
    if args.check:
        require(output.read_bytes() == (ROOT/'docs/p20'/output.name).read_bytes(),
                'review browser version, native reports and software recovery')


if __name__ == '__main__':
    main()
