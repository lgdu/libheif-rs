# SPDX-License-Identifier: LGPL-3.0-or-later
"""Prepare identical 2x2 monochrome grids for native C++ lifetime checks."""

from itertools import product
import sys
from common import ALPHA, CODECS, LIBS, WORK, check, save
from boxes import Directory, grid, aux, atom


def prepare():
    for codec in CODECS:
        d = Directory(codec)
        for i in range(3, 11):
            d.image(i)
        # Keep the formats distinguishable despite the common source tile.
        ops = [atom(b"irot", b"\x02")] if codec == "avif" else []
        grid(d, 1, 2, 2, 126, 116, 3, 4, 5, 6, extra=ops)
        grid(d, 2, 2, 2, 126, 116, 7, 8, 9, 10, extra=[aux(ALPHA), *ops])
        d.link(b"auxl", 2, 1)
        (WORK / f"progress.{codec}").write_bytes(d.encode())


def compare():
    rows = []
    control = {}
    complete = "B01234E"
    for side in LIBS:
        remaining = {
            (codec, workers, mask, shared, point)
            for codec, workers, mask, shared, point in product(
                range(2), (0, 3), range(2), range(2), (1, 4, 5, 8)
            )
            if not mask or point <= 4
        }
        for line in (WORK / side / "owners.txt").read_text().splitlines():
            row = line.split(",")
            key = tuple(map(int, row[:5]))
            remaining.remove(key)
            codec, workers, mask, shared, point = key
            contested = bool(shared and (mask or point > 4))
            # A timeout here is only an observation about serialization.
            # No application reference is released using a timer.
            expected = complete * ((point - 1) // 4) + "B01234"[: 2 + (point - 1) % 4 + 1] + "E"
            check(row[5] == "1" or (contested and row[5] == "0" and side == "upstream"), line)
            check(row[6:10] == ["12/0", "0", str(point), expected], line)
            for off, planes in ((10, 1 + mask), (14, 2 - mask)):
                code, digest, polls, events = row[off : off + 4]
                check(code == "0/0" and int(digest) != 0, line)
                check(polls == str(4 * planes) and events == complete * planes, line)
                check(
                    control.setdefault((codec if off == 14 or shared else 1 - codec, planes), digest)
                    == digest,
                    line,
                )
            rows.append(
                [
                    side,
                    CODECS[codec],
                    workers,
                    "alpha" if mask else "color",
                    shared,
                    point,
                    int(contested),
                    *row[5:],
                ]
            )
        check(not remaining, remaining)
    check(len(set(control.values())) == 4, control)
    save(
        "owners",
        "library codec workers lane shared poll shared_alpha peer_before_release cancel failed_hash polls events peer peer_hash peer_polls peer_events retry retry_hash retry_polls retry_events",
        rows,
    )


if __name__ == "__main__":
    if sys.argv[1:] == ["--prepare"]:
        prepare()
    else:
        compare()
