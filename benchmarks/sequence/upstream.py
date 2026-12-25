#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Match Catch2 root cases by name. JUnit 'tests' counts assertions, not cases."""

import argparse
import csv
from pathlib import Path
from xml.etree import ElementTree
from interop import ROOT, require
from profiles import save

EXTRA = {
    'sdtp_sample_limit': {71},
    'track_reference_duplicates': {77},
    'file_layout': {148},
    'image_description_metadata': {410},
    'hevc_brands': {347},
}


ADDITIONAL = {'region', 'tai', 'text', 'text_internal', 'omaf_boxes', 'omaf'}


def selected(directory, additional=False):
    with (ROOT / 'docs/compatibility/test-cases.csv').open() as f:
        for row in csv.reader(f):
            if row[0] != 'Catch2':
                continue
            suite, name = row[1:3]
            line = int(row[-1].rsplit('#L', 1)[1])
            if additional:
                if suite not in ADDITIONAL:
                    continue
            elif not (
                suite.startswith(('sequence_', 'uncompressed_sequence_')) or line in EXTRA.get(suite, ())
            ):
                continue
            tests = ElementTree.parse(directory / 'results' / (suite + '.xml')).find('testsuite')
            require(tests.get('errors') == tests.get('failures') == '0', suite)
            root = [t for t in tests.findall('testcase') if t.get('name') == name]
            require(len(root) == 1, (suite, name))
            skipped = root[0].find('skipped') is not None
            yield [suite, line, name, 'skipped' if skipped else 'passed']


if __name__ == '__main__':
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT / 'target/sequence-upstream')
    ap.add_argument('--check', action='store_true')
    ap.add_argument(
        '--additional', action='store_true', help='check P10 regions and annotations separately'
    )
    args = ap.parse_args()
    rows = list(selected(args.work, args.additional))
    require(len(rows) == (19 if args.additional else 45), 'upstream inventory changed')
    print(len(rows), 'cases,', sum(r[-1] == 'passed' for r in rows), 'passed')
    name = 'sequence-upstream-additional' if args.additional else 'sequence-upstream'
    save(args.work, name, 'suite line name libheif', rows, args.check)
