#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Observe exact live-canvas limits and both lanes after delayed decoder failures."""

import csv
from itertools import product
import os
from pathlib import Path
import subprocess
import sys

from p234_pause import pauses

PLANE = 64 * 64 + 15
RGB = 64 * 64 * 3 + 15
OK, LIMIT, END = "0/0", "6/1000", "13/0"
DURATIONS = [37, 20, 55, 16, 62, 30, 40]


def require(condition, info):
    if not condition:
        raise ValueError(info)


def check_still(row, reader, payload):
    _, api, loose, cached, held, rgb, actual, below, exact = row
    native = PLANE if api == 6 or reader == "rust" else 0
    temporary = cached * PLANE if api == 6 else 0
    # Scratch canvases are released with the decoder before conversion.
    peak = max(native + temporary, native + RGB * rgb)
    if loose and reader == "upstream":
        # libheif uses the copy's total on add_plane_safe, then checks
        # the actual context cap when allocating the packed output.
        peak = (native + RGB) * rgb
    expected = payload + held * PLANE + peak
    require((actual, below, exact) == (expected, 0, 1), (reader, row, expected))
    return [reader, api, loose, cached, held, "rgb" if rgb else "native", payload, actual, below, exact]


def check_movie(row, reader, orders):
    _, api, lane, slot, pressure, injected, initial, retry, y, a, dt, *tail = row
    slot, pressure, lane = int(slot), int(pressure), int(lane)
    require(injected == str(int(lane >= 0)), row)
    require(
        initial == (LIMIT if lane >= 0 or (pressure >= 3 and (api == "6" or reader == "rust")) else OK),
        (reader, row),
    )
    expected = [(32 + int(orders[0][i]), 160 + int(orders[1][i]), DURATIONS[i]) for i in range(slot, 7)]
    actual = [] if retry != OK else [(int(y), int(a), int(dt))]
    end = tail.pop()
    actual += [tuple(map(int, r.split("."))) for r in tail]
    if reader == "rust" or initial == OK:
        require(actual == expected and end == END and retry == OK, (reader, row, expected))
    else:
        # Upstream does not rewind the dequeued picture(s) after a callback
        # failure. Keep this result independent of the Rust acceptance rule.
        require(
            end == "7/0" and len(actual) == len(expected) - 1 and retry == ("7/0" if slot == 6 else OK),
            (reader, row),
        )
        for i, (color, alpha, duration) in enumerate(actual):
            require(
                color == expected[i + 1][0]
                and duration == expected[i][2]
                and alpha == expected[i + int(lane == 1 or (lane == -1 and pressure == 3))][1],
                (reader, row),
            )
    return [
        reader,
        api,
        {0: "color", 1: "alpha", -1: "budget"}[lane],
        slot,
        pressure,
        initial,
        retry,
        *expected[0],
        y,
        a,
        dt,
        len(actual),
        end,
        int(actual == expected and end == END),
    ]


def save(output, name, fields, rows):
    with (output / f"p234-{name}.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(fields.split())
        writer.writerows(rows)
    print(name, len(rows))


def main(run, reference, output):
    output.mkdir(exist_ok=True, parents=True)
    size, *orders = subprocess.check_output([run / "inputs", run], text=True, timeout=60).splitlines()
    require(len(orders) == 2 and all(sorted(order) == list("0123456") for order in orders), orders)
    canvases, retries, pools, resumed = [], [], [], []
    for reader, path in [("upstream", reference), ("rust", run / "rust")]:
        env = dict(os.environ, LD_LIBRARY_PATH=str(path) + ":" + os.environ["LD_LIBRARY_PATH"])
        for api in (5, 6):
            resumed.extend(pauses(run, env, path, reader, api, orders, DURATIONS))
            result = subprocess.check_output(
                [run / "decoder", path / "libheif.so.1", str(api), *orders],
                cwd=run,
                env=env,
                timeout=90,
                text=True,
            )
            still_keys = set(product([api], range(1 + (api == 6)), (0, 2), (0, 2), (0, 1)))
            movie_keys = {(api, lane, i, 0) for lane in range(2) for i in range(7)} | {
                (api, -1, 2, n) for n in range(1, 5)
            }
            for row in csv.reader(result.splitlines()):
                if row[0] == "still":
                    still_keys.remove(tuple(map(int, row[1:6])))
                    canvases.append(check_still([row[0], *map(int, row[1:])], reader, int(size)))
                else:
                    require(row[0] == "movie", row)
                    movie_keys.remove(tuple(map(int, row[1:5])))
                    retries.append(check_movie(row, reader, orders))
            require(not still_keys and not movie_keys, (reader, still_keys, movie_keys))
            for short in (0, 1):
                run_pool = subprocess.check_output(
                    [run / "decoder", path / "libheif.so.1", str(api), *orders, size, str(short)],
                    cwd=run,
                    env=env,
                    timeout=60,
                    text=True,
                )
                workers, count, logical, cap, status, pixel, before, after = run_pool.strip().split(",")
                require(
                    [int(workers), int(count), int(logical), int(cap)]
                    == [2, 4096, 4096 * PLANE, 4097 * PLANE + int(size) - short],
                    run_pool,
                )
                require(status == (LIMIT if short and api == 6 else OK) and pixel == "32", run_pool)
                require(0 < int(before) <= int(after), run_pool)
                pools.append(
                    [reader, api, short, workers, count, logical, cap, status, pixel, before, after]
                )
    save(
        output,
        "pause",
        "reader api reader_api path lane sample io_error prefetched delivered failures "
        "parked reads partial_reads opened errors end exact trace transfers calls",
        resumed,
    )
    save(
        output,
        "pool",
        "reader api one_byte_short workers canvases logical_bytes cap result next_y before_hwm_kib after_hwm_kib",
        pools,
    )
    save(
        output,
        "canvases",
        "reader api relaxed_copy cached held output packet_bytes minimum_bytes below exact",
        canvases,
    )
    save(
        output,
        "retries",
        "reader api fault slot pressure initial retry expected_y expected_alpha expected_duration "
        "y alpha duration delivered end complete",
        retries,
    )


if __name__ == "__main__":
    main(*(Path(a).resolve() for a in sys.argv[1:]))
