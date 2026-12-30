#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare Rust ICC transforms with macOS. No panel or luminance claims."""

import csv
from itertools import product
from math import isfinite
from pathlib import Path
import struct
import subprocess
import sys

from p182_grid import require
from p218_profiles import inputs


def probes(mode):
    hdr = mode.startswith("hdr")
    yield "black", (0,) * 3
    yield "white", (8192 if hdr else 65535,) * 3
    if hdr:
        yield "display-peak", (16384,) * 3
        for v in (16385, 24576, 32768, 49152, 65535):
            yield "super-white", (v,) * 3
    for rgb in product((0, 512, 4096, 8192, 12288, 16384, 32768, 49152, 65535), repeat=3):
        if rgb[0] == rgb[1] == rgb[2]:
            continue
        yield "over-peak" if hdr and max(rgb) > 16384 else "colours", rgb


def floating(mode, rgb):
    scale = (4 if mode.startswith("hdr") else 1) / 65535
    if mode == "hdr-shoulder":
        y = sum(x * k for x, k in zip(rgb, (0.2627, 0.678, 0.0593))) * scale
        scale *= (1 + y / 16) / (1 + y)
    return tuple(x * scale for x in rgb)


def compare(work, label, profile, style, intent, mode):
    tests = list(probes(mode))
    cmd = [work / "colorsync", profile, style, str(intent), mode]
    data = b"".join(struct.pack("<3d", *floating(mode, p)) for _, p in tests)
    system = subprocess.run(cmd, input=data, stdout=subprocess.PIPE, timeout=45)
    if system.returncode != 77 or label not in ("D7", "D7-v3-no-id"):
        system.check_returncode()
    ref = system.stdout
    cmd = [work / "device", profile, str(intent), mode]
    data = b"".join(struct.pack("<3H", *p) for _, p in tests)
    rust = subprocess.run(cmd, input=data, stdout=subprocess.PIPE, check=True, timeout=45).stdout
    source = mode == "source"
    profile_version = profile.read_bytes()[8]
    first = list(struct.iter_unpack("<3d", ref))
    second = list(struct.iter_unpack("<3d" if source else "<3H", rust))
    require(len(second) == len(tests), "Rust result count")
    if system.returncode == 77:
        require(not first and profile_version == 3, "unexpected rejected profile")
        yield [label, profile_version, intent, mode, "system-rejected", 0, "", "", "", "", ""]
        return
    require(len(first) == len(tests), "ColorSync result count")
    rows = {}

    def code(x):
        return min(65535, max(0, round(x * 65535)))

    for (group, _), a, b in zip(tests, first, second):
        if not source:
            b = tuple(x / 65535 for x in b)
        require(all(map(isfinite, a + b)), "nonfinite component")
        delta = [abs(code(x) - code(y)) for x, y in zip(a, b)]
        extended = [abs(x - y) for x, y in zip(a, b)]
        rows.setdefault(group, []).append((delta, extended, a, b))
    for group, values in rows.items():

        def single(index):
            return " ".join(f"{x:.7f}" for x in values[0][index]) if len(values) == 1 else ""

        errors = [e for v in values for e in v[0]]
        raw = max(e for v in values for e in v[1])
        # A saturated component can match on the display even if its
        # linear value differs. Record the latter separately.
        yield [
            label,
            profile_version,
            intent,
            mode,
            group,
            len(values),
            f"{sum(errors) / len(errors):.5f}",
            max(errors),
            f"{raw:.7f}",
            single(2),
            single(3),
        ]


def main():
    work = Path(sys.argv[1])
    devices = [(k, work / (k + ".icc"), k) for k in ("sRGB", "Display-P3")]
    devices.extend(
        (label, path, "file") for label, kind, path in inputs(work / "icc", True) if kind == "matrix"
    )
    require(len(devices) == 6, "matrix profile set")
    # D7 declares version 3.4. Keep its original bytes, then control for the
    # profile ID and version independently. No test changes production input.
    original = next(path.read_bytes() for label, path, _ in devices if label == "D7")
    require(original[8:12] == bytes([3, 0x40, 0, 0]), "D7 version")
    for version in (3, 2):
        label = f"D7-v{version}-no-id"
        control = work / (label + ".icc")
        data = bytearray(original)
        data[84:100] = bytes(16)
        data[8] = version
        control.write_bytes(data)
        devices.append((label, control, "file"))
    results = []
    for d, (intent, mode) in product(
        devices, product((1, 3), ("source", "display", "hdr-clip", "hdr-shoulder"))
    ):
        records = list(compare(work, *d, intent, mode))
        results.extend(records)
        print(
            d[0],
            intent,
            mode,
            max(row[7] for row in records) if records[0][5] else records[0][4],
            flush=True,
        )
    with (work.parent / "p223-colorsync.csv").open("w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(
            "target icc_version intent mode group samples mean_code16 max_code16 peak_float_delta system_rgb rust_rgb".split()
        )
        w.writerows(results)


if __name__ == "__main__":
    main()
