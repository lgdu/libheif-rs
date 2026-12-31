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
async ({ cases, route, depth }) => {
  const {createHeicReader, createHeicStillDecoder} = await import('./webcodecs.mjs');
  const reader = await createHeicReader();
  const still = await createHeicStillDecoder();
  const rows = [];
  for (const c of cases) {
    const file = new Uint8Array(await (await fetch(c.name)).arrayBuffer());
    let ref, software;
    if (depth) {
      ref = new Uint8Array(await (await fetch(c.name+'.rgba')).arrayBuffer());
      software = still(file);
      if (software.format !== 'RGBA' || software.width !== c.width || software.height !== c.height ||
          software.data.length !== ref.length || software.data.some((v,i) => v !== ref[i]))
        throw new Error('explicit software RGBA mismatch ' + c.name);
    }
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
      const row = [c.name, hardwareAcceleration, claim.status, result.status, result.frames,
                   frame.backend, frame.format, hex, c.sha];
      if (route) {
        let calls = 0;
        const preferred = await reader.decodeStill(file, { ...options, preferSoftwareMonochrome: true,
          softwareFallback(input, opts) { calls++; return still(input, opts); }
        });
        const sha = await crypto.subtle.digest('SHA-256', preferred.data);
        const direct = Array.from(new Uint8Array(sha), b => b.toString(16).padStart(2, '0')).join('');
        if (c.mono) {
          if (calls !== 1 || 'nativeFailure' in preferred || preferred.backend !== 'wasm' ||
              preferred.width !== c.width || preferred.height !== c.height ||
              preferred.format !== 'RGBA' || direct !== c.sha)
            throw new Error('monochrome routing or reference mismatch ' + c.name);
        } else if (preferred.backend !== frame.backend || direct !== hex ||
                   preferred.nativeFailure !== frame.nativeFailure || calls !== retries) {
          throw new Error('color control changed ' + c.name);
        }
        row.push(preferred.backend, calls, preferred.nativeFailure ?? '', direct);
      }
      if (depth) {
        // Record the actual surface even when a hardware preference was
        // requested. A browser accepting the request does not identify its GPU.
        let samples = 0, changes = 0, max = 0;
        if (frame.format === 'RGBA') {
          if (frame.data.length !== ref.length) throw new Error("RGBA extent");
          samples = ref.length;
          for (let i=0; i<samples; i++) {
            const delta = Math.abs(frame.data[i]-ref[i]);
            if (delta) changes++;
            max = Math.max(max,delta);
          }
        }
        row.push(frame.sourceFormat ?? '', frame.colorSpace?.matrix ?? '',
                 String(frame.colorSpace?.fullRange ?? ''), samples,
                 samples ? changes : '', samples ? max : '', software.data.length);
      }
      rows.push(row);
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
        if (row['chroma'] != 400 and row['path'] != 'examples/example.heic'
                and not (args.depth and row['depth'] >= 10)):
            continue
        name = f'sample-{i}.heic'
        width, height, rgba = reference(args.reference, file)
        tasks.append(dict(name=name, width=width, height=height, mono=row['chroma'] == 400, sha=sha256(rgba).hexdigest()))
        selected[name] = row
        assets[name] = file
        if args.depth:
            assets[name+'.rgba'] = rgba
    require(len(tasks) == (23 if args.depth else 9), 'unexpected monochrome or high-depth panel')
    with sync_playwright() as pw:
        for profile in PROFILES:
            prefs = {'dom.media.webcodecs.h265.enabled': True} if profile == 'firefox-h265' else {}
            browser = (pw.chromium.launch(executable_path=args.chromium) if profile == 'chromium'
                       else pw.firefox.launch(firefox_user_prefs=prefs))
            with browser:
                page = local_page(browser, assets)
                results = page.evaluate(CHECK, dict(cases=tasks, route=args.route, depth=args.depth))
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
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument('--check', action='store_true')
    mode.add_argument('--route', action='store_true', help='verify opt-in monochrome routing')
    mode.add_argument('--depth', action='store_true', help='include 10/12-bit color stills and inspect surfaces')
    args = ap.parse_args()
    if args.depth:
        args.route = True
    rows = list(run(args))
    output = args.work / ('web-routing.csv' if args.route else 'web-monochrome.csv')
    if args.depth:
        output = args.work / 'p232-surfaces.csv'
    with output.open('w', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        extra = ('preferred', 'software_calls', 'native_error', 'preferred_sha256') if args.route else ()
        if args.depth:
            extra += ('surface', 'matrix', 'full_range', 'rgba_values', 'changed_values', 'max_delta',
                      'software_exact_values')
        writer.writerow(('runtime', 'version', 'source', 'path', 'chroma', 'depth', 'crop',
                         'preference', 'claim', 'actual', 'frames', 'backend', 'format',
                         'output_sha256', 'reference_rgba_sha256', *extra))
        writer.writerows(rows)
    if args.check:
        require(output.read_bytes() == (ROOT/'docs/p20'/output.name).read_bytes(),
                'review browser version, native reports and software recovery')


if __name__ == '__main__':
    main()
