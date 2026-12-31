#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Match conditional Cargo results by crate, harness and test name."""
from collections import Counter
import csv
from pathlib import Path
import re
import sys


def align(runs, logs):
    """Cargo reports one Doc-tests line even when rustdoc runs multiple batches."""
    split = next((i for i, (_, _, docs) in enumerate(runs) if docs), len(runs))
    if len(logs) < len(runs) or (split == len(runs) and len(logs) != split):
        raise ValueError(f'{len(runs)} Cargo targets but {len(logs)} test batches')
    yield from zip(runs[:split], logs[:split], strict=True)
    # Rust 2024 may run compile_fail examples separately. Identify nonempty
    # batches by source paths, not by the number of preceding doc batches.
    docs = [name for _, _, name in runs[split:]]
    if not all(docs):
        raise ValueError('unexpected Cargo target after doc-tests')
    for log in logs[split:]:
        owners = {p.replace('-', '_') for p in re.findall(r'^test crates/([^/]+)/', log, re.M)}
        if not owners and re.search(r'^test result: ok\. 0 passed; 0 failed; 0 ignored;', log, re.M):
            continue
        if len(owners) != 1 or not owners.issubset(docs):
            raise ValueError(f'unidentified doc-test batch: {owners}')
        yield ('', '', owners.pop()), log


def cases(work, group, result):
    stderr = (work / (group + '.err')).read_text()
    stdout = (work / (group + '.log')).read_text()
    runs = re.findall(r'^ +(?:Running (.*) \((.*)\)|Doc-tests (\S+))$', stderr, re.M)
    logs = re.split(r'^running \d+ tests?$', stdout, flags=re.M)[1:]
    owner = {'av1': 'heif_avif', 'eight-avif': 'heif_avif', 'eight-heic': 'heif_heic'}.get(group)
    found = []
    for (source, binary, docs), log in align(runs, logs):
        if 'test result: ok.' not in log:
            raise ValueError(f'incomplete {group}: {source or docs}')
        if docs:
            owner, source = docs, 'doc-tests'
        target = Path(binary).name
        if source == 'unittests src/lib.rs':
            owner = target.rsplit('-', 1)[0]
        if not owner:
            raise ValueError(f'unknown target {target}')
        names = re.findall(r'^test (.+?) \.\.\. ' + result + r'(?:, .*|)$', log, re.M)
        summary = re.search(r'test result: ok\. (\d+) passed; 0 failed; (\d+) ignored;', log)
        if not summary or len(names) != int(summary[1 if result == 'ok' else 2]):
            raise ValueError(f'inconsistent {result} count for {owner} {source}')
        found.extend((owner, source, name) for name in names)
    if not found:
        raise ValueError(f'empty {group}: {result}')
    return found


FIELDS = ['group', 'crate', 'harness', 'test', 'result']


def replayed(work, simd):
    expected = Counter(cases(work, 'workspace', 'ignored'))
    rows = []
    for group in ['pinned', 'fixtures', 'parameters', 'av1', 'eight-avif', 'eight-heic', simd, 'modern']:
        rows.extend((group, *case, 'ok') for case in cases(work, group, 'ok'))
    if Counter(row[1] for row in rows if row[0] == simd and row[3] == f'hdr::{simd}::tests::matrix_stages') != Counter(['heif_heic', 'heif_avif']):
        raise ValueError(f'missing {simd} diagnostics')
    seen = Counter(row[1:4] for row in rows)
    if seen != expected or max(seen.values()) != 1:
        raise ValueError(f'missing {expected-seen}, unexpected {seen-expected}')
    return sorted(rows)


def main(work, simd='avx2'):
    rows = replayed(work, simd)
    with (work / 'conditional.csv').open('w', newline='') as output:
        writer = csv.writer(output, lineterminator='\n')
        writer.writerow(FIELDS)
        writer.writerows(rows)
    print(len(cases(work, 'workspace', 'ok')), 'regular,', len(rows), 'conditional Rust tests passed')


if __name__ == '__main__':
    main(Path(sys.argv[1]), *sys.argv[2:])
