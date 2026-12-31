# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare native factory choice and worker teardown with opposite codec switches."""

from itertools import product
import os
from common import LIBS, WORK, check, save, run

ORDERS = {"h": "HH", "a": "AA", "ha": "HA", "ah": "AH", "flip": "HAAHHA", "swap": "AHHAAH"}


def cases():
    for side, reverse, choice, name, cap, threads in product(
        LIBS, (0, 1), (0, 5, 6), ORDERS, (1, 3, 5, 7), (1, 3)
    ):
        key = [side, reverse, choice, name, cap, threads]
        env = dict(os.environ, LD_LIBRARY_PATH=f"{LIBS[side]}:{os.getenv('LD_LIBRARY_PATH', '')}")
        (line,) = run(WORK / "pools", reverse, choice, f"pool-{name}.heif", cap, threads, env=env)
        row = line.split(",")
        lead = int(row[0])
        check(lead in (5, 6) and (side != "rust" or lead == 5 + reverse), key, row)
        frames = str(min(cap, 6))
        check(row[1:5] == ["0/0", "13/0" if cap == 7 else "0/0", frames, frames], key, row)
        # Upstream stores a set of pointers. Compare its default against
        # its own list, never against addresses in a different process.
        api = choice or lead
        sequence = ORDERS[name][: cap + 1]
        count = len(sequence)
        check(row[5] == "".join(str(api) + letter for letter in sequence), key, row)
        opened, active, disposed, closed, hevc, av1, limits, initial, observed, final = map(int, row[6:])
        check((opened, active, disposed, closed) == (count, 2, count, count), key, row)
        check(
            (hevc, av1, limits) == (sequence.count("H"), sequence.count("A"), count if api == 6 else 0),
            key,
            row,
        )
        check(initial == final and initial > 0 and observed >= initial + (threads > 1), key, row)
        yield key + row


if __name__ == "__main__":
    save(
        "pools",
        "library reverse requested layout stop threads first read result frames exact factories opened live_before_release freed_before_deinit freed hevc av1 limits baseline_tasks observed_tasks final_tasks",
        cases(),
    )
