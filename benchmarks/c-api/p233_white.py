#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Isolate display profile white-point handling without requiring a monitor."""

import argparse
import csv
from hashlib import sha256
from itertools import product
from math import isfinite
from pathlib import Path
import struct
import subprocess
import tempfile

from p182_grid import require
from p214_icc import lcms
from p218_profiles import inputs
from p223_colorsync import probes, floating


def variants(data):
    require(data[8:16] == b"\4\0\0\0mntr", "D1 version")
    tags = {}
    for off in range(132, 132 + 12 * int.from_bytes(data[128:132], "big"), 12):
        typ, p, n = struct.unpack_from(">4sII", data, off)
        tags[typ] = (off, p, n)
    d50 = data[68:80]
    _, w, wn = tags[b"wtpt"]
    directory, a, an = tags[b"chad"]
    require(
        wn == 20 and an == 44 and data[w : w + 4] == b"XYZ " and data[a : a + 4] == b"sf32", "D1 tags"
    )
    d65 = data[w + 8 : w + 20]
    d60 = struct.pack(">3i", *(round(x * 65536) for x in (0.95265, 1.0, 1.00883)))
    yield "D1", "D65", "original", data
    for version, white, adapt in product(
        (2, 4), ("D65", "D50", "D60"), ("Bradford", "identity", "absent")
    ):
        value = bytearray(data)
        value[84:100] = bytes(16)
        value[8:12] = bytes([4, 0, 0, 0]) if version == 4 else bytes([2, 0x40, 0, 0])
        value[w + 8 : w + 20] = {"D65": d65, "D50": d50, "D60": d60}[white]
        if adapt == "identity":
            value[a + 8 : a + 44] = struct.pack(">9i", *(65536 if i % 4 == 0 else 0 for i in range(9)))
        elif adapt == "absent":
            # Remove the tag reference only, leaving unrelated offsets intact.
            end = 132 + 12 * len(tags)
            value[directory:end] = data[directory + 12 : end] + bytes(12)
            value[128:132] = (len(tags) - 1).to_bytes(4, "big")
        yield f"v{version}-{white}-{adapt}", white, adapt, bytes(value)


def rust(worker, path, intent, mode, tests, extra=()):
    data = b"".join(struct.pack("<3H", *rgb) for rgb in tests)
    out = subprocess.run(
        [worker, path, str(intent), mode, *extra],
        input=data,
        stdout=subprocess.PIPE,
        check=True,
        timeout=30,
    ).stdout
    if mode == "source":
        return struct.unpack(f"<{3 * len(tests)}d", out)
    return [x / 65535 for x in struct.unpack(f"<{3 * len(tests)}H", out)]


def code(x):
    return min(65535, max(0, round(65535 * x)))


def text(values):
    return " ".join(f"{x:.7f}" for x in values[3:6])


def compare(args, path, data, label, white, adapt, intent, mode):
    tests = [rgb for _, rgb in probes(mode)]
    inp = [v for rgb in tests for v in floating(mode, rgb)]
    result = rust(args.worker, path, intent, mode, tests)
    relative = result if intent == 1 else rust(args.worker, path, 1, mode, tests)
    version = ""
    if args.colorsync:
        command = [args.colorsync, path, "file", str(intent), mode]
        blob = struct.pack(f"<{len(inp)}d", *inp)
        p = subprocess.run(command, input=blob, stdout=subprocess.PIPE, timeout=30)
        if p.returncode == 77 and label != "D1":
            require(not p.stdout, "partial refused profile")
            ref = ()
        else:
            p.check_returncode()
            ref = struct.unpack(f"<{len(inp)}d", p.stdout)
    else:
        ref, version = lcms([x * 65535 for x in inp], path, intent, mode == "source")
    out = dict(
        profile=label,
        sha256=sha256(data).hexdigest(),
        version=data[8],
        wtpt=white,
        chad=adapt,
        mode=mode,
        intent=intent,
        engine="ColorSync" if args.colorsync else f"lcms-{version}",
        pixels=len(ref) // 3,
        white_engine=text(ref),
        white_rust=text(result),
        white_relative=text(relative),
        max_code16="",
        max_relative="",
        peak_linear_delta="",
        negative="",
        above_one="",
    )
    if ref:
        require(
            len(result) == len(ref) and all(map(isfinite, ref)) and all(map(isfinite, result)),
            "conversion data",
        )

        def delta(r):
            return max(abs(code(a) - code(b)) for a, b in zip(ref, r))

        out.update(
            max_code16=delta(result),
            max_relative=delta(relative),
            peak_linear_delta=f"{max(abs(a - b) for a, b in zip(result, ref)):.7f}"
            if mode == "source"
            else "",
            negative=sum(x < 0 for x in ref),
            above_one=sum(x > 1 for x in ref),
        )
        if not args.colorsync:
            require(out["max_code16"] <= 2, f"{label} {mode} {intent}, delta {out['max_code16']}")
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--worker", type=Path, required=True)
    p.add_argument("--cache", type=Path, required=True)
    p.add_argument("--colorsync", type=Path)
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args()
    base = next(path for name, _, path in inputs(args.cache, False) if name == "D1")
    rows = []
    with tempfile.TemporaryDirectory() as tmp:
        for label, white, adapt, data in variants(base.read_bytes()):
            path = Path(tmp) / (label + ".icc")
            path.write_bytes(data)
            for intent, mode in product((1, 3), ("source", "display", "hdr-clip", "hdr-shoulder")):
                rows.append(compare(args, path, data, label, white, adapt, intent, mode))
            print(
                label,
                rows[-4]["white_engine"],
                rows[-4]["max_code16"],
                rows[-4]["max_relative"],
                flush=True,
            )
    require(len(rows) == 152, "missing control")
    with args.output.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
