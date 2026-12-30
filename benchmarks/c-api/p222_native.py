#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate short C structs and the old and replacement C++ handle independently."""

import csv
import platform
from pathlib import Path
import sys

CODECS = ("heic", "avif")
SIDES = ("upstream", "rust")


def check(ok, *context):
    if not ok:
        raise ValueError(context)


def read(folder, case):
    with (folder / f"{case}.txt").open(newline="") as f:
        return list(csv.reader(f))


def save(folder, case, fields, values):
    with (folder / f"p222-{case}.csv").open("w", newline="") as f:
        dest = csv.writer(f, lineterminator="\n")
        dest.writerow(["os", "arch", *fields.split()])
        for row in values:
            dest.writerow([platform.system(), platform.machine(), *row])


def verify(root, report):
    hashes = []
    prefix = []
    for codec in CODECS:
        a, b = (read(root / side, codec) for side in SIDES)
        check(len(a) == 13 and a == b, codec, a, b)
        check(a[0][:3] == ["v1", "0", "64x64"], codec, a[0])
        hashes.append("-".join(a[0][2:]))
        prefix.extend([[codec, *row] for row in a])
    check(hashes[0] != hashes[1], "controls must have distinct pixels")
    save(report, "prefix", "codec call ignore_or_error dimensions_or_subcode pixels_or_image", prefix)
    rows = []
    for side in SIDES:
        for section, expected in [
            ("header", {"ok", "read", "seek", "timeout", "eof", "recover", "rebind"}),
            ("media", {"ok", "pause", "read", "partial", "seek", "timeout", "eof", "rebind"}),
        ]:
            records = read(root / side, section)
            cases = {(str(i), mode) for i in range(2) for mode in expected}
            for tag, idx, op, *values in records:
                cases.remove((idx, op))
                i = int(idx)
                # Upstream reuses the context's current item ID. Our old
                # handle must keep its original reader and content.
                rebound = op == "rebind" and side == "upstream"
                visible = hashes[1 - i if rebound else i]
                late = section == "media"
                failure = op in {"read", "seek", "partial", "timeout", "eof"}
                if late:
                    called, injected, paused, parallel, status, pixels, retry, after = values
                    check(tag == "late" and called == str(int(not rebound)), side, op, values)
                    check(paused == str(int(op == "pause")), op, values)
                    check(retry == "0/0" and after == visible, side, op, values)
                    stage = "decode" if failure else "done"
                else:
                    stage, status, pixels, injected = values
                    # The clap inputs are contiguous from byte 0. Skipping
                    # an unnecessary seek is valid. The media case moves
                    # the cursor away and must actually fault on both sides.
                    if side == "rust" and op == "seek" and injected == "0":
                        failure = False
                    check(tag == "cpp" and stage == ("open" if failure else "done"), op, values)
                    retry = after = parallel = ""
                check(injected == str(int(failure)), side, op, values)
                terminal = op in {"timeout", "eof"}
                error = ("2/100" if late == terminal else "2/0") if failure else "0/0"
                check(
                    status == error and pixels == ("-" if failure else visible),
                    side,
                    section,
                    op,
                    values,
                )
                rows.append(
                    [
                        side,
                        CODECS[i],
                        section,
                        op,
                        injected,
                        stage,
                        status,
                        pixels,
                        retry,
                        after,
                        parallel if op == "pause" else "",
                    ]
                )
            check(not cases, "incomplete", cases)
    save(
        report,
        "reader",
        "library codec input operation injected stage code pixels retry retry_pixels independent_within_2s",
        rows,
    )
    print(len(prefix), "short option cases and", len(rows), "reader results verified")


if __name__ == "__main__":
    verify(Path(sys.argv[1]), Path(sys.argv[2]))
