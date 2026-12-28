#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Render the historical HEIC tables and charts from anonymous RGB8 summaries."""
import argparse
import csv
from html import escape
import json
from pathlib import Path
from statistics import geometric_mean, median
import sys

from corpus import HERE, ROOT, require
from perf import FIXTURES, SDK_SHA256, SDK_VERSION

CSV = HERE/'rgb8.csv'
PROFILE = HERE/'rgb8-x86.csv'
PARTS = ('total', 'codec', 'other')
PROFILE_FIELDS = ['sample', 'libde265_rs'] + [
    f'{version}_{part}_ns' for version in ('before', 'after') for part in PARTS]
HOSTS = {'aarch64': 'ARM64', 'x86_64': 'x86-64'}
STACKS = ('upstream', 'same_codec', 'rust')
PHONES = ('iPhone 24 MP', 'iPhone 48 MP')
SAMPLES = [label for label, _ in FIXTURES] + list(PHONES)
FIELDS = ['arch', 'cpus', 'sample', 'width', 'height', 'grid', 'libde265_rs'] + [
    key+suffix for key in STACKS for suffix in ('_median_ns', '_peak_kib')]


def reduce_run(report):
    """Strip paths, hashes and host metadata. Preserve half-nanosecond medians."""
    count = report['runs']
    require((count, report['warmups']) == (12, 2), 'expected 12 measured trials and two warmups')
    require(report.get('sdk') == SDK_VERSION and report['arch'] in SDK_SHA256 and
            report['links']['rust']['decoder'] == SDK_SHA256[report['arch']],
            f'expected the official libde265-rs {SDK_VERSION} shared library')
    for row in report['rows']:
        values = [report['arch'], row['cpus'], row['label'], row['width'], row['height'], row['grid'],
                  report['sdk']]
        for key in STACKS:
            trials = row['trials_ns_kib'][key]
            require(len(trials) == count and all(t > 0 and m > 0 for t, m in trials), 'bad trial')
            values += [median(t for t, _ in trials), max(m for _, m in trials)]
        yield values


def reduce_profile(report):
    """Reduce nested serial measurements. Subtract within each trial first."""
    profile = report['profile']
    require(report['arch'] == 'x86_64' and report['sdk'] == SDK_VERSION
            and (report['warmups'], report['runs']) == (2, 12)
            and profile['cpu'] == report['cpus'][0]
            and profile['decoder'] == report['links']['rust']['decoder'] == SDK_SHA256['x86_64'],
            'unexpected profile environment')
    serial = [r for r in report['rows'] if r['cpus'] == 1]
    for row, timing in zip(serial, profile['rows'], strict=True):
        require(row['label'] == timing['label'], 'different profile input')
        values = [row['label'], report['sdk']]
        for key in ('before', 'after'):
            trials = timing['total_codec_ns'][key]
            require(len(trials) == 12 and all(0 < c < t for t, c in trials), 'invalid profile trial')
            values.extend((median(t for t, _ in trials), median(c for _, c in trials),
                           median(t-c for t, c in trials)))
        yield values


def read_profile():
    with PROFILE.open(newline='', encoding='utf-8') as f:
        reader = csv.DictReader(f)
        require(reader.fieldnames == PROFILE_FIELDS, 'unexpected profile columns')
        rows = list(reader)
    require([r['sample'] for r in rows] == SAMPLES, 'incomplete x86-64 profile')
    for row in rows:
        require(row['libde265_rs'] == SDK_VERSION, 'unexpected profile SDK')
        for field in PROFILE_FIELDS[2:]:
            row[field] = float(row[field])
            require(0 < row[field] < 10**12, 'invalid profile timing')
        for version in ('before', 'after'):
            total, codec, other = (row[f'{version}_{part}_ns'] for part in PARTS)
            require(max(codec, other) < total, 'invalid component median')
    return rows


def profile_table(scores, profile):
    baseline = {r['sample']: r['upstream_median_ns'] for r in scores
                if r['arch'] == 'x86_64' and r['cpus'] == '1'}
    lines = ['| 输入 | HEVC 原耗时 | HEVC 新耗时 | 调用外原耗时 | 调用外新耗时 | HEVC 新占比 | 2× 总预算 |',
             '|---|---:|---:|---:|---:|---:|---:|']
    for row in profile:
        sample = row['sample']
        base = baseline[sample]
        codec = row['after_codec_ns']
        before, after = row['before_other_ns'], row['after_other_ns']
        lines.append(f"| {sample} | {row['before_codec_ns']/1e6:.3f} | {codec/1e6:.3f} | "
                     f"{before/1e6:.3f} | {after/1e6:.3f} | "
                     f"{codec/row['after_total_ns']:.1%} | {base/2e6:.3f} |")
    return '\n'.join(lines)


def read_table(source=CSV):
    with source.open(newline='', encoding='utf-8') as f:
        reader = csv.DictReader(f)
        require(reader.fieldnames == FIELDS, 'unexpected benchmark columns')
        rows = list(reader)
    expected = {(a, str(n), s) for a in HOSTS for i, s in enumerate(SAMPLES)
                for n in ([1] if i < 2 else [1, 2])}
    dimensions = {}
    for r in rows:
        key = r['arch'], r['cpus'], r['sample']
        require(key in expected, f'duplicate or unknown measurement {key}')
        expected.remove(key)
        require(r['libde265_rs'] == SDK_VERSION, 'unexpected decoder release')
        size = (int(r['width']), int(r['height']))
        require(min(size) > 0 and dimensions.setdefault(r['sample'], size) == size, 'inconsistent size')
        require(int(r['grid']) == (SAMPLES.index(r['sample']) >= 2), 'wrong image layout')
        for name in FIELDS[7:]:
            r[name] = float(r[name]) if name.endswith('_ns') else int(r[name])
            require(0 < r[name] < 10**12, 'invalid time or peak RSS')
    require(not expected, 'incomplete RGB8 panel')
    return rows


def relative(group, key):
    speed = geometric_mean(r['upstream_median_ns']/r[key+'_median_ns'] for r in group)
    rss = geometric_mean(r[key+'_peak_kib']/r['upstream_peak_kib'] for r in group)
    return speed, rss


def ratios(group, key):
    speed, rss = relative(group, key)
    return f'{speed:.2f}×', f'{100*(rss-1):+.1f}%'.replace('-', '−')


def highlights(rows):
    en, zh = [], []
    for arch, name in HOSTS.items():
        group = [r for r in rows if r['arch'] == arch and r['cpus'] == '2']
        speed, rss = relative(group, 'rust')
        mem = f'{abs(100*(rss-1)):.1f}%'
        timing = f'{speed:.2f}× as fast' if speed >= 1 else f'{100*(1/speed-1):.1f}% longer to decode'
        change = 'lower' if rss < 1 else 'higher'
        en.append(f'- **{name}** · {timing}, {mem} {change} peak RSS')
        change_zh = '下降' if rss < 1 else '上升'
        timing_zh = f'速度为基线的 {speed:.2f} 倍' if speed >= 1 else f'耗时增加 {100*(1/speed-1):.1f}%'
        zh.append(f'**{name}** {timing_zh}，峰值 RSS {change_zh} {mem}。')
    return (f'**Six tiled images, two CPUs** · libheif-rs + [libde265-rs {SDK_VERSION}]'
            f'(https://github.com/lgdu/libde265-rs/releases/tag/{SDK_VERSION})\n\n'
            + '\n'.join(en),
            f'**6 张 HEIC 网格图双核解码** · libheif-rs + libde265-rs {SDK_VERSION}\n\n'
            + '\n'.join('- '+line for line in zh))


def summary(rows):
    table = ['| Linux host | CPUs | Inputs | libheif-rs + libde265 | libheif-rs + libde265-rs |',
             '|---|---:|---|---:|---:|']
    results = []
    for arch, name in HOSTS.items():
        for n, grid, title in [('1', '0', '2 single images'), ('1', '1', '6 grids'), ('2', '1', '6 grids')]:
            group = [r for r in rows if (r['arch'], r['cpus'], r['grid']) == (arch, n, grid)]
            cells = [' · '.join(ratios(group, k)) for k in STACKS[1:]]
            table.append(f'| {name} | {n} | {title} | {cells[0]} | **{cells[1]}** |')
        host = [r for r in rows if r['arch'] == arch]
        both = target_counts(host, 'rust')[2]
        results.append(f'**{both} of {len(host)} cases** on {name}')
    table += ['', 'With libde265-rs, we met both targets (at least 2× speedup and 30% lower peak RSS)',
              'in ' + ' and '.join(results) + '. Each file counts once per CPU budget.']
    return '\n'.join(table)


def target_counts(group, key):
    fast = [2*r[key+'_median_ns'] <= r['upstream_median_ns'] for r in group]
    small = [10*r[key+'_peak_kib'] <= 7*r['upstream_peak_kib'] for r in group]
    return sum(fast), sum(small), sum(f and s for f, s in zip(fast, small))


def targets(rows):
    lines = ['| Host | CPUs | Build | Files | ≥2× speedup | ≥30% less RSS | Both |',
             '|---|---:|---|---:|---:|---:|---:|']
    for arch, name in HOSTS.items():
        for n in ('1', '2'):
            group = [r for r in rows if r['arch'] == arch and r['cpus'] == n]
            for key, label in [('same_codec', 'Same codec'), ('rust', 'Rust codec')]:
                fast, small, both = target_counts(group, key)
                lines.append(f'| {name} | {n} | {label} | {len(group)} | {fast} | {small} | {both} |')
    return '\n'.join(lines)


def details(rows):
    lines = []
    for arch, name in HOSTS.items():
        for n in ('1', '2'):
            lines += [f'### {name} on {n} CPU'+('s' if n == '2' else ''), '',
                      '| Input | Baseline | Same codec | Speedup | RSS change | Rust codec | Speedup | RSS change |',
                      '|---|---:|---:|---:|---:|---:|---:|---:|']
            for r in rows:
                if r['arch'] != arch or r['cpus'] != n:
                    continue
                cells = [r['sample']]
                for k in STACKS:
                    ms = r[k+'_median_ns']/1e6
                    mib = r[k+'_peak_kib']/1024
                    cells.append(f'{ms:.3f} / {mib:.2f}')
                    if k != 'upstream':
                        cells.extend(ratios([r], k))
                lines.append('| '+' | '.join(cells)+' |')
            lines.append('')
    return '\n'.join(lines).rstrip()


def chart(rows, dark, mobile):
    """Two independent zero-based axes shared across both hosts."""
    bg, ink, muted, rule, base, rust = (
        ('#101923', '#f0f6fc', '#b4c4d7', '#314154', '#91a7c6', '#51dbb1') if dark else
        ('#f8fafc', '#12243b', '#455b72', '#d8e2ec', '#728aa7', '#008267'))
    same = '#97aaff' if dark else '#5269c2'
    better, worse = ('#66e5c2', '#ffb18b') if dark else ('#03634f', '#984114')
    width, height = (416, 626) if mobile else (960, 516)
    svg = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
           f'viewBox="0 0 {width} {height}" role="img">',
           '<title>Two-CPU HEIC decode on ARM64 and x86-64</title>',
           '<desc>Median time in ms and peak resident memory in MiB. Shorter bars are better.</desc>',
           f'<rect width="{width}" height="{height}" rx="14" fill="{bg}"/>',
           '<g font-family="system-ui,Segoe UI,Arial,sans-serif" style="font-variant-numeric:tabular-nums">']

    def label(x, y, text, size=16, fill=ink, weight=500, anchor='start'):
        svg.append(f'<text x="{x}" y="{y}" text-anchor="{anchor}" fill="{fill}" '
                   f'font-size="{size}" font-weight="{weight}">{escape(text)}</text>')

    def rect(x, y, w, h, color, radius=3):
        svg.append(f'<rect x="{x}" y="{y}" width="{w:.2f}" height="{h}" rx="{radius}" fill="{color}"/>')

    label(18, 35, 'iPhone HEIC → RGB8', 23, ink, 700)
    if mobile:
        label(397, 34, '2 CPUs', 16, muted, 600, 'end')
        label(18, 145, 'Decode time (ms)', 16, muted, 600)
        label(221, 145, 'Peak RSS (MiB)', 16, muted, 600)
    else:
        label(18, 61, '2 CPUs  ·  shorter bars are better', 15, muted)
        label(24, 98, 'Input', 16, muted, 600)
        label(173, 98, 'Decode time (ms)', 16, muted, 600)
        label(523, 98, 'Speedup', 16, muted, 600, 'end')
        label(550, 98, 'Peak RSS (MiB)', 16, muted, 600)
        label(925, 98, 'Change', 16, muted, 600, 'end')
    legends = ('libheif + libde265', 'libheif-rs + libde265', 'libheif-rs + libde265-rs')
    for i, (color, name) in enumerate(zip((base, same, rust), legends)):
        x, y = (18, 52+i*23) if mobile else ((298, 499, 718)[i], 31)
        rect(x, y, 20, 13, color)
        label(x+27, y+13, name, 16, ink, 600)
    picked = [next(r for r in rows if (r['arch'], r['cpus'], r['sample']) == (a, '2', s))
              for a in HOSTS for s in PHONES]
    for i, r in enumerate(picked):
        y = 157+i*116 if mobile else 110+i*99
        rect(18, y, width-36, 1, rule, 0)
        arch, size = HOSTS[r['arch']], r['sample'].removeprefix('iPhone ')
        if mobile:
            label(18, y+26, f'{arch}  ·  {size}', 17, ink, 700)
        else:
            label(24, y+44, arch, 18, ink, 650)
            label(24, y+66, size, 16, muted)
        for x, field, scale, end in [(18 if mobile else 173, '_median_ns', 1e6, 523),
                                     (221 if mobile else 550, '_peak_kib', 1024, 925)]:
            high = max(row[k+field] for row in picked for k in STACKS)
            for j, (k, color) in enumerate(zip(STACKS, (base, same, rust))):
                value = r[k+field]
                length = value/high*(108 if mobile else 201)
                line = y+(51 if mobile else 31)+j*25
                rect(x, line-13, length, 15, color)
                label(round(x+length+8), line, f'{value/scale:.1f}', 16, ink, 600)
                if j and not mobile:
                    speed, change = ratios([r], k)
                    delta = change if field == '_peak_kib' else speed
                    label(end, line, delta, 17, better if value < r['upstream'+field] else worse, 700, 'end')
    return '\n'.join(svg+['</g>', '</svg>', ''])


def section(src, name, block):
    start, end = f'<!-- heic-{name}:start -->', f'<!-- heic-{name}:end -->'
    require(src.count(start) == src.count(end) == 1, f'missing markers for {name}')
    return src.split(start)[0]+start+'\n'+block+'\n'+end+src.split(end)[1]


def rendered():
    rows = read_table()
    intro, chinese = highlights(rows)
    overview, full = ROOT/'docs/guide/performance.md', HERE/'README.md'
    src = section(overview.read_text(encoding='utf-8'), 'highlight', intro)
    src = section(src, 'zh', chinese)
    yield overview, section(src, 'rgb8', summary(rows))
    src = section(full.read_text(encoding='utf-8'), 'targets', targets(rows))
    yield full, section(src, 'rgb8', details(rows))
    report = ROOT/'docs/heic-rgb8-x86.zh-CN.md'
    # The isolated profile uses its own baseline from the instrumented run.
    historical = read_table(HERE/'rgb8-1e2ddeb.csv')
    yield report, section(report.read_text(encoding='utf-8'), 'profile', profile_table(historical, read_profile()))
    for mobile, prefix in [(False, 'rgb8'), (True, 'rgb8-mobile')]:
        for dark in (False, True):
            yield HERE/(prefix+('-dark' if dark else '')+'.svg'), chart(rows, dark, mobile)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument('--summarize', type=Path, nargs='+', metavar='RUN_JSON')
    action.add_argument('--profile', type=Path, metavar='X86_RUN_JSON')
    action.add_argument('--write', action='store_true')
    action.add_argument('--check', action='store_true')
    args = parser.parse_args()
    if args.profile:
        writer = csv.writer(sys.stdout, lineterminator='\n')
        writer.writerow(PROFILE_FIELDS)
        writer.writerows(reduce_profile(json.loads(args.profile.read_text(encoding='utf-8'))))
        return
    if args.summarize:
        writer = csv.writer(sys.stdout, lineterminator='\n')
        writer.writerow(FIELDS)
        for path in args.summarize:
            writer.writerows(reduce_run(json.loads(path.read_text(encoding='utf-8'))))
        return
    for path, data in rendered():
        if args.check:
            require(path.read_text(encoding='utf-8') == data, f'stale benchmark output in {path.name}')
        else:
            path.write_text(data, encoding='utf-8')


if __name__ == '__main__':
    main()
