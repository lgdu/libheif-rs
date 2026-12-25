#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Audit fresh P10 reports against the checked-in per-suite results, without copying media."""

import argparse
import csv
from hashlib import sha256
from io import StringIO
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / 'docs'
BASELINE = DOCS / 'p10-regression.csv'

# Reports are counted once even when later batches also use them. A match
# means the outcome is unchanged, including documented skips and differences.
GROUPS = [
    ('corpus', 'HEIC 公开集合', 'heic-public'),
    ('corpus', 'AVIF 官方集合', 'avif-official avif-alpha-precision p10-transparent'),
    ('P10.1', 'AVIF 逐帧', 'avif-sequence'),
    ('P10.2', '多轨和循环', 'avif-tracks'),
    ('P10.3', 'AVIF 随机访问', 'avif-seek'),
    ('P10.4', '编辑和帧延迟', 'avif-edits avif-delay'),
    ('P10.5', 'HEIC 逐帧', 'heic-sequence'),
    ('P10.6', 'HEIC 随机访问', 'heic-seek heic-seek-aux'),
    ('P10.7', 'HEIC 显示顺序', 'heic-reorder'),
    ('P10.8', '动画编码与重编码', 'sequence-encode sequence-reencode'),
    ('P10.9', 'B 帧和独立封面', 'sequence-composition sequence-gops sequence-public-cover'),
    ('P10.10', '开放 GOP 和分层 B 帧', 'sequence-open-gop sequence-pyramid-limits'),
    ('P10.11', '封面、预乘和辅助轨', 'sequence-auxiliary'),
    ('P10.12', '变速、时基和描述切换', 'sequence-timeline'),
    ('P10.13', '轨道与原始样本', 'sequence-tracks'),
    ('P10.14', '重排、倒放和跨格式', 'sequence-dynamic sequence-dynamic-public'),
    ('P10.15', '多静图与深度', 'sequence-depth sequence-depth-public'),
    ('P10.16', '区域与蒙版', 'regions'),
    ('P10.17', '注释与时间戳', 'annotations'),
    ('P10.18', '外部播放器', 'sequence-players'),
    ('P10.19', '旧透明轨与反例', 'sequence-legacy-alpha sequence-legacy-controls'),
    ('P10.20', '兼容导出和透明合成', 'sequence-export sequence-export-alpha'),
    ('P10.21', '联合导出与预览', 'sequence-joint sequence-preview sequence-preview-public'),
    ('P10.22', '音频剪辑和变帧率', 'sequence-audio sequence-vfr sequence-vfr-rgb'),
    ('P10.23', '直接重封装', 'sequence-remux'),
    ('P10.24', '深度标定与相机投影', 'sequence-calibration camera-projection'),
    ('P10.25', '压缩蒙版与注释更新', 'annotation-updates annotation-public'),
    (
        'P10.26',
        '版本和编码配置',
        'sequence-option-copy sequence-profiles sequence-reordered-vfr sequence-upstream',
    ),
    ('P10.27', '原版区域与注释用例', 'sequence-upstream-additional'),
]


def require(ok, message):
    if not ok:
        raise ValueError(message)


def records(path):
    with path.open(encoding='utf-8', newline='') as f:
        return list(csv.DictReader(f))


def check_paths(heic, avif):
    # A row can describe a second output format. It is not a second sample.
    frozen = records(ROOT / 'benchmarks/heic-public/samples.csv')
    expected = {(r['source'], r['path']) for r in frozen}
    main = [(r['source'], r['path']) for r in heic if r['mode'] in ('rgb8', 'rgba8')]
    require(len(main) == len(expected) == 106 and set(main) == expected, 'HEIC sample inventory')
    manifest = json.loads((ROOT / 'benchmarks/avif-gain/official.json').read_text())
    expected = {(repo, path) for repo, group in manifest.items() for path in group['samples']}
    main = [(r['repository'], r['path']) for r in avif if r['mode'] == 'primary']
    require(len(main) == len(expected) == 251 and set(main) == expected, 'AVIF sample inventory')


def result_file(results, name):
    if name == 'p10-transparent':
        return results / 'transparent-final' / 'verified.csv'
    if name in ('avif-sequence', 'avif-tracks', 'avif-seek', 'avif-edits', 'avif-delay'):
        folder = results / 'tracks'
    elif name.startswith(('avif-', 'heic-')):
        folder = results
    else:
        folder = results / 'bin'
    return folder / (name + '.csv')


def collect(results):
    check_paths(
        records(result_file(results, 'heic-public')), records(result_file(results, 'avif-official'))
    )
    buf = StringIO()
    writer = csv.writer(buf, lineterminator='\n')
    writer.writerow(['phase', 'area', 'file', 'rows', 'sha256'])
    seen = set()
    failures = []
    for phase, area, names in GROUPS:
        for name in names.split():
            require(name not in seen, 'duplicate report ' + name)
            seen.add(name)
            expected = DOCS / (name + '.csv')
            actual = result_file(results, name)
            if not actual.is_file():
                failures.append(f'{phase} missing {actual}')
                continue
            require(not actual.samefile(expected), f'{phase} baseline used as input: {name}')
            data = actual.read_bytes()
            if data != expected.read_bytes():
                failures.append(f'{phase} differs: {name}')
                continue
            count = len(records(actual))
            require(count > 0, 'empty ' + name)
            writer.writerow([phase, area, expected.name, count, sha256(data).hexdigest()])
    require(not failures, '\n'.join(failures))
    return buf.getvalue().encode()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--results', type=Path, required=True)
    parser.add_argument('--check', action='store_true', help='also verify the published report inventory')
    args = parser.parse_args()
    output = args.results / BASELINE.name
    require(output.resolve() != BASELINE.resolve(), 'use a separate results directory')
    report = collect(args.results)
    if args.check:
        require(report == BASELINE.read_bytes(), 'P10 inventory changed')
    if output.exists():
        require(not output.samefile(BASELINE), 'use a separate results directory')
    output.write_bytes(report)
    rows = list(csv.DictReader(StringIO(report.decode())))
    count = sum(int(row['rows']) for row in rows)
    print(f'{len(rows)} reports, {count} records match. Includes controls, differences and skips.')
