#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check instrumented output against the scored run before recording worker spans."""
import csv
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace

from perf import inputs, require


def main(work):
    build = json.loads((work / 'measurements.json').read_text())
    cases = dict(inputs(SimpleNamespace(data=work, download=False, extra=[])))
    fields = 'tiles workers direct wall_ns codec_ns rgb_ns copy_ns'.split()
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow(['arch', 'commit', 'sample', 'cpus', 'trial', 'rgb_sha256', *fields])
    for row in build['rows']:
        label, n = row['label'], row['cpus']
        if label not in cases or not row['grid']:
            continue
        os.sched_setaffinity(0, build['cpus'][:n])
        cmd = ['./grid', cases[label], str(n)]
        with (work / 'latency/grid.rgb').open('w+b') as f:
            subprocess.run(cmd + ['verify'], stdout=f, check=True)
            f.seek(0)
            f.readline()
            h = hashlib.sha256()
            while block := f.read(1 << 20):
                h.update(block)
        require(h.hexdigest() == row['rgb_sha256'], label)
        for i in range(-1, 13):
            data = list(map(int, subprocess.check_output(cmd).split()))
            require(len(data) == len(fields), label)
            if i > 0:
                writer.writerow([build['arch'], build['commit'], label, n, i, h.hexdigest(), *data])


if __name__ == '__main__':
    main(Path(sys.argv[1]).resolve())
