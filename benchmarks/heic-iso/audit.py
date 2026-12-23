#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate balanced A/D trials and print aggregate results for one or more directories."""
import csv
import json
import math
from pathlib import Path
from statistics import geometric_mean, median
import sys
from run import output_signal


def read(path):
    with path.open(newline='') as f:
        return list(csv.DictReader(f))


def audit(folder):
    meta = json.loads((folder / 'metadata.json').read_text())
    checks = read(folder / 'pixels.csv')
    rounds = meta['runs']
    assert rounds > 0 and rounds % 2 == 0 and meta['warmup'] == 2
    assert meta['start'] < meta['end']
    assert meta['links']['A']['decoder'] != meta['links']['D']['decoder']
    assert 'container' in meta['links']['A'] and 'container' not in meta['links']['D']
    assert meta['grid_default'] in (0, 2, 4)
    assert len(meta['cpus']) == len(set(meta['cpus'])) == (meta['grid_default'] or 1)
    assert meta['threads'] == {'A': 1, 'D': len(meta['cpus'])}
    assert len(checks) == len({x['name'] for x in checks}) == meta['requested']
    passed = [x for x in checks if x['verified'] == 'True']
    assert len(passed) == meta['accepted']
    assert all(x['different_pixels'] == '0' for x in passed)
    assert meta['mode'] in ('iso', 'oppo', 'huawei') and meta['composite_workers'] == len(meta['cpus'])
    signal = output_signal(meta, meta.get('signal', 'linear'))
    oppo = meta['mode'] == 'oppo'
    if oppo:
        assert meta['links']['A']['turbojpeg'] == meta['links']['D']['turbojpeg']
    source = {'oppo': 'jxrs', 'iso': 'tmap', 'huawei': 'external'}[meta['mode']]
    assert all(all(x[k + '_equal'] == 'True' for k in (source, 'map', 'rgb', 'hdr')) for x in passed)
    positions = {item['name']: i for i, item in enumerate(checks)}
    if not passed:
        assert meta['measurements'] == 0
        print(folder.name, 'no matching images')
        return
    summary = read(folder / 'summary.csv')
    trials = read(folder / 'trials.csv')
    assert len(summary) == len(passed)
    assert len(trials) == meta['measurements'] == rounds * 2 * len(summary)
    for row, check in zip(summary, passed):
        index = positions[check['name']]
        assert all(row[k] == value for k, value in check.items() if value)
        assert row['mode'] == meta['mode']
        assert output_signal(row) == signal
        channels = int(row.get('map_channels', 1))
        depth = int(row.get('depth', 8))
        assert channels in (1, 3)
        ids = [int(row[k]) for k in ('base_id','tmap_id','gain_id')]
        if oppo:
            assert ids[0] > 0 and ids[1:] == [0, 0] and channels == 3 and int(row['scale']) == 2
        else:
            assert min(ids) > 0 and len(set(ids)) == 3
        base, alt = float(row['base_stops']), float(row['alt_stops'])
        low, high = sorted((base, alt))
        # Preserve audits of older, forward-only records. Current ISO
        # workers also compare the colour-space flag and transfer codes.
        if meta['mode'] == 'iso' and 'use_base_colour_space' in row:
            assert 0 <= low < high <= 7
            use_base = int(row['use_base_colour_space'])
            assert use_base in (0, 1)
            assert int(row['alternate_primaries']) in ((2,) if use_base else (1, 9, 12))
            assert depth in (8, 10)
            transfer = int(row['base_transfer'])
            assert transfer in (2, 13, 16, 18)
            if transfer == 18:
                assert row['source_primaries'] == 'Bt2020'
            if not use_base:
                assert row['source_primaries'] in ('Srgb', 'DisplayP3', 'Bt2020')
        else:
            assert depth == 8
            assert base == 0 < alt <= 7
        if 'output_primaries' in meta or 'output_primaries' in row:
            assert meta['mode'] == 'iso' and meta['display_headroom_stops'] == 1
            assert row['output_primaries'] == meta['output_primaries'] == 'Bt2020'
            assert row['source_primaries'] in ('Srgb', 'DisplayP3', 'Bt2020')
            assert float(row['output_stops']) == max(low, min(1., high))
        if meta['mode'] == 'huawei':
            assert meta['curve'] == 'external' and channels == 1
            assert [float(row[k]) for k in ('gain_min','gain_max','gamma','base_offset','alt_offset')] == [0,2,1,0,0]
        assert int(row['scale']) in (0,1,2,4)
        for suffix in (('', '_g', '_b') if channels == 3 else ('',)):
            assert -32 <= float(row['gain_min'+suffix]) <= float(row['gain_max'+suffix]) <= 32
            assert float(row['gamma'+suffix]) > 0
            assert all(math.isfinite(float(row[k+suffix])) for k in ('gamma','base_offset','alt_offset'))
        assert abs(2 ** float(row['alt_stops'])/float(row['headroom']) - 1) < 1e-6
        w,h,mw,mh,scale = [int(row[k]) for k in ('width','height','map_width','map_height','scale')]
        if scale == 0:
            assert meta['mode'] == 'iso' and (channels == 3 or float(row['gamma']) == 1)
            if channels == 3:
                assert 0 < mw <= w <= 4*mw and 0 < mh <= h <= 4*mh and w*mh == h*mw
            else:
                assert 0 < 2*mw <= w <= 4*mw and 0 < 2*mh <= h <= 4*mh
                assert 2*abs(w*mh-h*mw) <= 3*max(w,h)
        else:
            assert w == scale * mw
            padding = scale * mh - h
            assert padding == 0 or (channels == 1 and scale == padding == 4 and mh%2 == 0 and float(row['gamma']) == 1)
        assert 1 <= float(row['headroom']) <= 128
        obs = [t for t in trials if t['name'] == row['name']]
        assert len(obs) == rounds * 2
        for i in range(rounds):
            order = ['AD', 'DA'][(index + i) % 2]
            for j, k in enumerate(order):
                trial = obs[2*i+j]
                assert trial['mode'] == row['mode']
                assert int(trial['round']) == i+1 and int(trial['position']) == j+1 and trial['group'] == k
                assert int(trial['ns']) > 0 and int(trial['peak_kib']) > 0
        for key in 'AD':
            elapsed = [int(t['ns']) for t in obs if t['group'] == key]
            peaks = [int(t['peak_kib']) for t in obs if t['group'] == key]
            assert median(elapsed) / 1e6 == float(row[key+'_ms'])
            assert max(peaks) / 1024 == float(row[key+'_mib'])
            assert median(peaks) / 1024 == float(row[key+'_median_mib'])
        assert float(row['D_speedup']) == float(row['A_ms']) / float(row['D_ms'])
        assert float(row['D_reduction']) == 1 - float(row['D_mib']) / float(row['A_mib'])
        both = (2 * float(row['D_ms']) <= float(row['A_ms']) and
                10 * float(row['D_mib']) <= 7 * float(row['A_mib']))
        assert row['D_both'] == str(both)
    rgb = '/'.join(f'RGB{b}' for b in sorted({int(r.get('depth', 8)) for r in summary}))
    output = f"{signal} RGB{meta.get('output_depth', 16)}"
    print(folder.name, f"{len(summary)}/{len(checks)} {source}, gain, {rgb} and {output} equal, {len(trials)} trials checked")
    report('all', summary)


def report(name, summary):
    def col(k):
        return [float(r[k]) for r in summary]
    ms = [sum(col(k + '_ms')) for k in 'AD']
    mib = [max(col(k + '_mib')) for k in 'AD']
    speeds = col('D_speedup')
    reduction = 1 - geometric_mean(d/a for a, d in zip(col('A_mib'), col('D_mib')))
    print(f"  {name} n={len(summary)}, sum {ms[0]:.2f}→{ms[1]:.2f} ms, "
          f"max {mib[0]:.2f}→{mib[1]:.2f} MiB ({1-mib[1]/mib[0]:.2%} lower), "
          f"geo {geometric_mean(speeds):.4f}x ({min(speeds):.3f}–{max(speeds):.3f}) RSS {reduction:.3%} lower, "
          f"time/mem/both {sum(v>=2 for v in speeds)}/{sum(v>=0.3 for v in col('D_reduction'))}/"
          f"{sum(r['D_both']=='True' for r in summary)}")
    for r in summary:
        if r['D_both'] != 'True':
            print(f"    miss {r['name']} {float(r['D_speedup']):.4f}x {float(r['D_reduction']):.2%}")


if __name__ == '__main__':
    if not __debug__ or len(sys.argv) < 2:
        raise SystemExit('usage: python3 audit.py single parallel')
    for arg in sys.argv[1:]:
        audit(Path(arg))
