# SPDX-License-Identifier: LGPL-3.0-or-later
"""Deterministic P24 reports. Media stay in the disposable client directory."""
import csv
import os
from pathlib import Path


def check(test, *details):
    if not test:
        raise ValueError(details)


def save(name, fields, rows):
    output = Path(os.environ["P24_REPORT"]) / f"p24-{name}.csv"
    keys = fields.split()
    lines = list(rows)
    check(lines and all(len(row) == len(keys) for row in lines), name, keys)
    with output.open("w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(keys)
        w.writerows(lines)
    print(name, len(lines))
