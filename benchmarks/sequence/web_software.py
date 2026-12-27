#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare the optional software still decoder in two browsers to libheif RGBA8."""

import argparse
from collections import Counter
import csv
import hashlib
import json
import os
from pathlib import Path
import subprocess

from profiles import ROOT, save
from web_public import WORK, manifest, prepare, require

# Keep frames in the browser. Return a full-frame digest on the common path;
# compare every RGBA byte in the same page only when the digest differs.
RUN = """
async ({file, expected}) => {
  const decode = await (globalThis.decoder ??= import('./webcodecs.mjs')
    .then(m => m.createHeicStillDecoder()));
  const input = new Uint8Array(await (await fetch(file)).arrayBuffer());
  let frame;
  try { frame = decode(input); }
  catch(e) {
    if (e.name !== 'HeicError') throw e;
    return {status: e.code};
  }
  const {width,height,data,format,planes} = frame;
  if (format !== 'RGBA' || planes.length !== 1 || planes[0].offset ||
      planes[0].stride !== width * 4 || data.length !== width * height * 4)
    throw Error('invalid software output');
  const digest = await crypto.subtle.digest('SHA-256', data);
  const sha = Array.from(new Uint8Array(digest), n => n.toString(16).padStart(2,'0')).join('');
  let changed = 0, max = 0;
  if (expected && sha !== expected) {
    const ref = new Uint8Array(await (await fetch(file + '.rgba')).arrayBuffer());
    if (ref.length !== data.length) throw Error('reference size mismatch');
    for (let i=0; i<data.length; ++i) {
      if (ref[i] !== data[i]) {
        ++changed;
        max = Math.max(max, Math.abs(ref[i] - data[i]));
      }
    }
  }
  return {width,height,status:'decoded',sha,changed,max};
}
"""


def reference(exe, path):
    out = subprocess.run([exe, path, '1', 'rgba8'], stdout=subprocess.PIPE, timeout=180, check=True)
    pos = out.stdout.index(b'\n')
    w, h, depth = map(int, out.stdout[:pos].split())
    rgba = out.stdout[pos + 1:]
    require(depth == 8 and len(rgba) == w * h * 4, f'bad reference output for {path}')
    return w, h, rgba


NODE = """
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {createHeicStillDecoder, HeicError} from './webcodecs.mjs';

const decode = await createHeicStillDecoder(readFileSync('heif_software.wasm'));
const rows = JSON.parse(readFileSync(0, 'utf8')).map(path => {
  try {
    const frame = decode(readFileSync(path));
    return ['decoded', String(frame.width), String(frame.height),
            createHash('sha256').update(frame.data).digest('hex')];
  } catch(e) {
    if (!(e instanceof HeicError)) throw e;
    return [e.code, '', '', ''];
  }
});
console.log(JSON.stringify(rows));
"""


def node_only(args):
    files = [(s, p) for s, p in prepare(manifest(), args.data, fetch=False)
             if s['category'] != 'sequence']
    with (ROOT / 'docs/p15/web-software.csv').open(encoding='utf-8', newline='') as stream:
        expected = [r for r in csv.DictReader(stream) if r['browser'] == 'chromium']
    result = subprocess.run(['node', '--input-type=module', '--eval', NODE], cwd=args.work,
                            input=json.dumps([str(p.resolve()) for _, p in files]),
                            stdout=subprocess.PIPE, text=True, check=True, timeout=600)
    rows = json.loads(result.stdout)
    for (sample, path), row, ref in zip(files, rows, expected, strict=True):
        fields = ['status', 'width', 'height', 'sha256']
        require(all(sample[k] == ref[k] for k in ('source', 'path', 'category')) and
                row == [ref[k] for k in fields], f'Node.js disagrees with browser on {path}')
    print('Node.js', Counter(row[0] for row in rows))


def run(args):
    from playwright.sync_api import sync_playwright
    from webcodecs import local_page

    files = prepare(manifest(), args.data, fetch=False)
    assets = {'': '<!doctype html><title>HEIC software decoding</title>'}
    for name in ('webcodecs.mjs', 'heif_software.wasm'):
        assets[name] = args.work / name
    with sync_playwright() as pw:
        browsers = {
            'chromium': pw.chromium.launch(executable_path=args.chromium),
            'firefox': pw.firefox.launch(),
        }
        pages = {name: local_page(browser, assets) for name, browser in browsers.items()}
        for i, (sample, path) in enumerate(files):
            if sample['category'] == 'sequence':
                continue  # Exercise the sequence with webcodecs.py --public.
            key = f'public-{i}.heic'
            assets[key] = path
            expected = ''
            if sample['category'] == 'still':
                w, h, pixels = reference(args.reference, path)
                expected = hashlib.sha256(pixels).hexdigest()
                assets[key + '.rgba'] = pixels
                del pixels
            values = []
            for name, page in pages.items():
                result = page.evaluate(RUN, dict(file=key, expected=expected))
                values.append(result)
                if expected:
                    require((result.get('width'), result.get('height')) == (w, h),
                            f'{name} failed to decode {path}: {result}')
                    status = 'same' if result['sha'] == expected else 'different'
                else:
                    require(result['status'] in ('invalid', 'unsupported-container'),
                            f'{name} control {path}: {result}')
                    status = 'rejected'
                print(name, sample['path'], status, result.get('max', ''), flush=True)
                yield [sample['source'], sample['path'], sample['category'], name,
                       browsers[name].version, result['status'], result.get('width', ''),
                       result.get('height', ''), result.get('sha', ''), expected,
                       result.get('changed', ''), result.get('max', ''), status]
            require(values[0] == values[1], f'browsers disagree on {path}')
            assets.pop(key + '.rgba', None)
        for browser in browsers.values():
            browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/webcodecs')
    parser.add_argument('--reference', type=Path, default=WORK / 'bin/reference')
    parser.add_argument('--data', type=Path, default=WORK / 'data')
    parser.add_argument('--chromium', default=os.getenv('CHROMIUM'))
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--node-only', action='store_true',
                        help='compare the same Wasm in Node.js to the checked-in browser results')
    args = parser.parse_args()
    if args.node_only:
        return node_only(args)
    rows = list(run(args))
    save(args.work, 'web-software',
         'source path category browser version status width height sha256 reference_sha256 changed_bytes max_error result',
         rows, False)
    if args.check:
        name = 'web-software.csv'
        require((args.work / name).read_bytes() == (ROOT / 'docs/p15' / name).read_bytes(),
                f'{name} changed')
    print(Counter(row[-1] for row in rows))


if __name__ == '__main__':
    main()
