# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run public clients against two distinct libraries, keeping all images in a temporary directory."""

import csv
from hashlib import sha256
import os
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from relation_cases import SAMPLES, DEPTH, ALPHA, atom  # noqa: E402,F401

ROOT = HERE.parents[2]
DATA = ROOT / "target/libheif-bench/libheif-1.23.7/tests/data"
WORK = Path(os.environ["P235_WORK"])
OUT = Path(os.environ["P235_REPORT"])
LIBS = {"upstream": Path(os.environ["P235_REF"]), "rust": WORK / "rust"}
CODECS = ("heic", "avif")
OK = "0/0"


def check(test, *details):
    if not test:
        raise ValueError(details)


def fnv(data):
    h = 14695981039346656037
    for b in data:
        h = ((h ^ b) * 1099511628211) & ((1 << 64) - 1)
    return f"{h:016x}"


def run(*cmd, env=None, timeout=30):
    proc = subprocess.run(list(map(str, cmd)), env=env, cwd=WORK, capture_output=True, timeout=timeout)
    check(not proc.returncode, cmd[0], cmd[2:6], proc.returncode, proc.stderr[-550:], proc.stdout[-150:])
    return proc.stdout.decode().splitlines()


def client(side, tool, *args):
    lib = LIBS[side]
    env = dict(
        os.environ, LD_LIBRARY_PATH=f"{lib}:{os.environ.get('LD_LIBRARY_PATH', '')}", LD_BIND_NOW="1"
    )
    env.pop("LD_PRELOAD", None)
    return run(WORK / tool, lib / "libheif.so.1", *args, env=env)


def one(side, tool, *args):
    (line,) = client(side, tool, *args)
    return line.split(",")


def with_attempts(fields, rows, identities):
    # Multiple getters can inspect the same item under different byte caps.
    # Private parameter sequences can revisit a default at a bound.
    columns = [fields.split().index(f) for f in identities.split()]
    counts = {}
    out = []
    for row in rows:
        key = tuple(row[i] for i in columns)
        counts[key] = counts.get(key, 0) + 1
        out.append((*row, counts[key]))
    return fields + " attempt", out


def save(name, fields, rows):
    out = OUT / f"p235-{name}.csv"
    rows = list(rows)
    check(rows, name)
    if name in ("attachments", "directory"):
        fields, rows = with_attempts(fields, rows, "codec case operation id arguments")
    if name == "private":
        fields, rows = with_attempts(fields, rows, "format first api parameter generic input")
    with out.open("w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(fields.split())
        for row in rows:
            check(len(row) == len(fields.split()), name, row)
            w.writerow(row)
    print(name, len(rows), sha256(out.read_bytes()).hexdigest()[:12])


class Comparison:
    """Record successful comparisons, including intentional differences pinned by each caller."""

    def __init__(self):
        self.rows = []

    def load(self, codec, case, data):
        self.codec = codec
        self.case = case
        (WORK / "base.bin").write_bytes(data if isinstance(data, bytes) else data.encode())

    def call(self, op, i, *args, expected=OK, difference=None):
        a, b = [one(side, "probe", "base.bin", op, i, *args) for side in LIBS]
        key = (self.codec, self.case, op, i, " ".join(map(str, args)))
        check(a[0] == expected and b[0] == expected, key, a, b)
        if difference is None:
            check(a == b, key, a, b)
        else:
            check(a != b and difference(a, b), key, a, b)
        self.rows.append((*key, ",".join(a), ",".join(b), int(a == b)))
        return b

    def raw(self, i, strict=0, ignore=0, space=99, chroma=99):
        fields = self.call("decode", i, strict, ignore, space, chroma)
        check(
            fields[1] == fields[3] == fields[5] == OK and not fields[7] and fields[8],
            self.case,
            i,
            fields,
        )
        return fields

    def report(self, name):
        save(name, "codec case operation id arguments upstream rust same", self.rows)
