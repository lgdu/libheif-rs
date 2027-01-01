# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reports share the runner's private working directory. Include no media."""
import csv
import os
from pathlib import Path


def save(name, fields, rows):
    dest = Path(os.environ["P25_REPORT"]) / f"p25-{name}.csv"
    count = 0
    with dest.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        fields = fields.split()
        writer.writerow(fields)
        for r in rows:
            if len(r) != len(fields):
                raise ValueError((name, fields, r))
            writer.writerow(r)
            count += 1
    if not count:
        raise ValueError(f"empty {name} report")
    print(name, count, flush=True)
