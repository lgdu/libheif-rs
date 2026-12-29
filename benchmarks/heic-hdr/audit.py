#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate balanced A/D trials and print aggregate results for one or more directories."""
import csv
import json
from pathlib import Path
from statistics import geometric_mean, median
import sys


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
    assert len(meta['cpus']) == (4 if meta['grid_default'] else 1)
    assert meta['threads'] == {'A': 1, 'D': len(meta['cpus'])}
    assert len(checks) == len({x['name'] for x in checks}) == meta['requested']
    passed = [x for x in checks if x['verified'] == 'True']
    assert len(passed) == meta['accepted']
    assert all(x['different_pixels'] == '0' for x in passed)
    assert all(all(x[k + '_equal'] == 'True' for k in ('map', 'rgb', 'hdr')) for x in passed)
    assert meta['mode'] == 'hdr' and meta['composite_workers'] == len(meta['cpus'])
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
        assert int(row['width']) == 2 * int(row['map_width'])
        assert int(row['height']) == 2 * int(row['map_height'])
        assert 1 <= float(row['headroom']) <= 128
        obs = [t for t in trials if t['name'] == row['name']]
        assert len(obs) == rounds * 2
        for i in range(rounds):
            order = ['AD', 'DA'][(index + i) % 2]
            for j, k in enumerate(order):
                trial = obs[2*i+j]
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
        memory = 10 * float(row['D_mib']) <= 7 * float(row['A_mib'])
        if 'D_memory_ok' in row:
            assert row['D_memory_ok'] == str(memory)
        else:
            # Archived pre-P20 results used a threshold on full display time.
            assert row['D_both'] == str(memory and 2 * float(row['D_ms']) <= float(row['A_ms']))
    print(folder.name, f"{len(summary)}/{len(checks)} Y8, RGB8 and HDR16 equal, {len(trials)} trials checked")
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
          f"peak passes {sum(10*d<=7*a for a,d in zip(col('A_mib'), col('D_mib')))}/{len(summary)}")
    for r in summary:
        if 10*float(r['D_mib']) > 7*float(r['A_mib']):
            print(f"    miss {r['name']} {float(r['D_speedup']):.4f}x {float(r['D_reduction']):.2%}")


if __name__ == '__main__':
    if not __debug__ or len(sys.argv) < 2:
        raise SystemExit('usage: python3 audit.py single parallel')
    for arg in sys.argv[1:]:
        audit(Path(arg))
