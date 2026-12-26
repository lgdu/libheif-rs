#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Preflight pinned HEIC samples through the WebAssembly demuxer, offline.

Build with benchmarks/sequence/build-webcodecs.sh first. No browser or decoder
is involved. A demuxed input still needs a supported WebCodecs configuration.
"""

import argparse
from collections import Counter
import csv
import json
from pathlib import Path
import subprocess
import sys

from profiles import ROOT, save

sys.path.insert(0, str(ROOT / 'benchmarks/heic-public'))
from corpus import WORK, manifest, prepare, require

FIELDS = ('source path category status reason codec coded_width coded_height '
          'width height depth chroma crop segments chunks keys duration_us')
NODE = """
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { createHeicReader, HeicError } from './webcodecs.mjs';

const reader = await createHeicReader(readFileSync('heif_webcodecs.wasm'));
const inputs = JSON.parse(readFileSync(0, 'utf8'));
const rows = inputs.map(([file, movie]) => {
  let plan;
  try {
    plan = reader.demux(readFileSync(file), { movie });
  } catch (e) {
    if (!(e instanceof HeicError)) throw e;
    return { status: e.code, reason: e.message };
  }
  const { config, crop } = plan[0];
  const { description, codec, codedWidth, codedHeight } = config;
  const packets = plan.flatMap(s => s.chunks);
  if (plan.some(s => s.chunks[0]?.type !== 'key')) throw new Error('Missing IRAP');
  const timeline = movie ? packets.map(c => [
    c.timestamp, c.duration, +(c.type === 'key'), c.data.length,
    createHash('sha256').update(c.data).digest('hex'),
  ]) : [];
  return {
    status: 'demuxed', codec, coded_width: codedWidth, coded_height: codedHeight,
    width: crop?.width ?? codedWidth, height: crop?.height ?? codedHeight,
    depth: 8 + (description[17] & 7), chroma: [400,420,422,444][description[16] & 3],
    crop: +!!crop, segments: plan.length, chunks: packets.length,
    keys: packets.filter(c => c.type === 'key').length,
    duration_us: packets.reduce((n, c) => n + c.duration, 0), timeline,
  };
});
console.log(JSON.stringify(rows));
"""


def reference_timeline():
    """The public 24-frame sequence is in presentation order without B pictures."""
    with (ROOT / 'docs/heic-sequence.csv').open(encoding='utf-8', newline='') as f:
        for row in csv.DictReader(f):
            scale = int(row['timescale'])
            pts = int(row['pts'])
            start = (pts * 1_000_000 + scale // 2) // scale
            end = ((pts + int(row['duration'])) * 1_000_000 + scale // 2) // scale
            yield [start, end - start, int(row['sync']), int(row['sample_bytes']),
                   row['sample_sha256']]


def demux(work, files):
    """Return one row per verified manifest entry, preserving manifest order."""
    inputs = [(str(file.resolve()), sample['category'] == 'sequence') for sample, file in files]
    result = subprocess.run(['node', '--input-type=module', '--eval', NODE], cwd=work,
                            input=json.dumps(inputs), stdout=subprocess.PIPE, text=True,
                            check=True, timeout=120)
    with (ROOT / 'docs/heic-public.csv').open(encoding='utf-8', newline='') as f:
        native = {(r['source'], r['path']): r for r in csv.DictReader(f)}
    rows = []
    for (sample, _), data in zip(files, json.loads(result.stdout), strict=True):
        row = {key: sample[key] for key in ('source', 'path', 'category')}
        timeline = data.pop('timeline', None)
        if data['status'] == 'demuxed':
            name = row['path']
            ref = native[row['source'], name]
            require(row['category'] in ('sequence', 'still'), f'accepted control: {name}')
            require(ref['alpha'] == '0' and ref['grid'] == '0', f'unsupported layout: {name}')
            require((data['width'], data['height'], data['depth']) ==
                    (int(ref['width']), int(ref['height']), int(ref['bits'])),
                    f'native dimensions or depth differ: {name}')
            if row['category'] == 'sequence':
                require(timeline == list(reference_timeline()), f'sequence packets differ: {name}')
            else:
                require(data['chunks'] == 1 and data['duration_us'] == 0, f'still timing: {name}')
        rows.append(row | data)
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/webcodecs')
    parser.add_argument('--data', type=Path, default=WORK / 'data')
    parser.add_argument('--check', action='store_true', help='compare against docs/web-public.csv')
    args = parser.parse_args()
    require((args.work / 'web-public.csv').resolve() != (ROOT / 'docs/web-public.csv').resolve(),
            'do not overwrite the baseline')
    rows = demux(args.work, prepare(manifest(), args.data, fetch=False))
    save(args.work, 'web-public', FIELDS, [[r.get(k, '') for k in FIELDS.split()] for r in rows],
         args.check)
    print(len(rows), 'inputs', dict(Counter(r['status'] for r in rows)),
          sum(r.get('crop', 0) for r in rows), 'top-left crops')


if __name__ == '__main__':
    main()
