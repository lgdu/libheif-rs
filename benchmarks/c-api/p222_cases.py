#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Stock C ABI tests for shared item edits, retained pictures and reordered plugin output."""

import csv
import os
import subprocess
import sys
from pathlib import Path

DURATIONS = (37, 20, 55, 16, 62, 30, 40)
OK = "0/0"
LIMIT = "6/1000"
END = "13/0"


def check(ok, *details):
    if not ok:
        raise ValueError(details)


def save(report, name, header, rows):
    with (report / f"p222-{name}.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(header.split())
        writer.writerows(rows)
    print(name, len(rows))


def main(run, reference, report):
    libs = {"upstream": reference, "rust": run / "rust"}
    writeback = os.getenv("P24_WRITEBACK") == "1"

    def call(tool, side, *args):
        lib = libs[side]
        env = os.environ.copy()
        env["LD_LIBRARY_PATH"] = str(lib) + ":" + env["LD_LIBRARY_PATH"]
        result = subprocess.check_output(
            [run / tool, lib / "libheif.so.1", *args], env=env, text=True, timeout=120
        )
        return list(csv.reader(result.splitlines()))

    def rust(*args):
        return subprocess.check_output([run / "cases", *args], text=True, timeout=60).strip()

    graph = []
    charges = []
    thresholds = []
    for codec in ("heic", "avif"):
        for producer in libs:
            for mode in ("single", "batch", "split"):
                sample = run / f"{producer}-{codec}-{mode}.bin"
                call("graph", producer, codec, mode, sample)
                hashes = []

                def inspect(file, action, kind, owners, side, command="read"):
                    saved = run / f"{producer}-{codec}-{command}-{side}.bin"
                    extra = [] if command == "read" else [saved]
                    if extra:
                        saved.unlink(missing_ok=True)
                    rows = call("graph", side, codec, command, file, *extra)
                    row = rows[0]
                    check(len(row) == 8 and row[:4] == ["2", kind, kind, kind], row, file)
                    write = "0/0" if writeback and side == "rust" else "4/0"
                    check(rows[1:] == ([["write", write]] if extra else []), rows)
                    if extra and write == "0/0":
                        for reader in libs:
                            disk = call("graph", reader, codec, "read", saved)
                            check(disk == [row], command, reader, disk, row)
                    values = row[5::2]
                    if not hashes:
                        check(values[0] != values[1], values)
                        hashes.extend(values)
                    check(hashes == values, side, hashes, values)
                    expected = ["111-345" if i in owners else "000-000" for i in "12"]
                    check(row[4::2] == expected, side, file, row, expected)
                    graph.append(
                        [codec, producer, mode, action, side, *row, rows[1][1] if extra else ""]
                    )

                for side in libs:
                    inspect(
                        sample,
                        "read",
                        {"single": "1", "batch": "12", "split": "1+2"}[mode],
                        "1" if mode == "single" else "12",
                        side,
                    )
                    if mode == "single":
                        # Upstream reports the added edges but keeps its old auxiliary list.
                        inspect(
                            sample, "append", "1+2", "1" if side == "upstream" else "12", side, "append"
                        )
                        if side == "rust":
                            inspect(sample, "rollback", "1", "1", side, "rollback")
                if mode == "single":
                    continue
                for owner in (1, 2):
                    edited = run / "detach.bin"
                    sizes = list(map(int, rust(sample, str(owner), edited).split(",")))
                    for side in libs:
                        inspect(edited, f"remove-{owner}", str(3 - owner), str(3 - owner), side)
                if mode != "batch" or producer != "rust":
                    continue
                for side in libs:
                    *caps, threshold = call("graph", side, codec, "limits", sample)
                    check([int(r[0]) for r in caps] == [64000, 125000, 150000, 220000, 300000], caps)
                    for i, row in enumerate(caps):
                        expected = (
                            [LIMIT, LIMIT, LIMIT, "-"]
                            if i == 0
                            else [OK, LIMIT if i == 1 else OK, OK, "80"]
                        )
                        check(row[1:] == expected, side, codec, row, expected)
                        charges.append([codec, side, *row])
                    # The oracle keeps both iloc packets once read. Rust borrows
                    # the active packet and only charges it during each decode.
                    cold, warm, both, retry = map(int, threshold)
                    a, b = sizes
                    retained = side == "upstream"
                    check(warm == cold + (b if retained else 0), side, sizes, threshold)
                    check(
                        both == warm + 128 * 128 * 3 + 15 + (0 if retained else b - a), side, threshold
                    )
                    check(retry == warm - (64 * 64 + 15) + (0 if retained else b - a), side, threshold)
                    thresholds.append([codec, side, a, b, cold, warm, both, retry])
                check(thresholds[-2][4] == thresholds[-1][4], thresholds[-2:])
    save(
        report,
        "references",
        "codec writer grouping action reader visible thmb auxl depth first first_hash second second_hash imported_write",
        graph,
    )
    save(report, "images", "codec reader cap first second retry retry_pixel", charges)
    save(
        report,
        "thresholds",
        "codec reader packet_a packet_b first_cold first_warm both_warm retry_warm",
        thresholds,
    )

    sequence = run / "reorder.bin"
    order = rust(sequence)
    check(sorted(order) == list("0123456") and order != "0123456", order)
    sessions = []
    held = []
    for first in ("5", "6"):
        baseline = None
        for side in libs:
            rows = call("decoder", side, sequence, order, first)
            check(len(rows) == 4 and (baseline is None or rows == baseline), rows, baseline)
            baseline = rows
            for row, (api, stop) in zip(rows, ((5, 0), (6, 0), (5, 1), (6, 1)), strict=True):
                n = 3 if stop else 7
                slots = " ".join(
                    f"{user}.{duration}" for user, duration in zip(order[:n], DURATIONS[:n], strict=True)
                )
                check(row[:4] == [str(api), str(stop), slots, "stop" if stop else END], row, order)
                made, pushed, returned, drains, freed = map(int, row[4:])
                check(made == freed == 1 + stop and drains == 1 and returned == 7 + stop * 3, row)
                check(pushed == 7 + (max(map(int, order[:3])) + 1 if stop else 0), row)
                sessions.append([first, side, *row])
    for side in libs:
        rows = call("decoder", side, sequence, order, "5", "cap")
        check([r[0] for r in rows] == ["0", "5", "6"], rows)
        for row in rows:
            api, cap, accepted, err, retry, y, dt = row
            index = int(accepted)
            if side == "upstream" and api == "5":
                check(row[2:] == ["7", OK, END, "-1", "0"], row)
            else:
                check(0 < index < 7 and err == LIMIT and retry == OK, row)
                if side == "rust" or api == "6":
                    pixel = 32 + index * 21 if api == "0" else int(api) * 16 + int(order[index])
                    check(int(y) == pixel and int(dt) == DURATIONS[index], order, row)
                    if api != "0":
                        check(index == 2, row)
            held.append([side, *row])
    save(
        report,
        "sessions",
        "registered_first reader api interrupted slot_duration status opened pushed emitted flushed closed",
        sessions,
    )
    save(report, "frames", "reader api cap retained result retry retry_pixel retry_duration", held)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
