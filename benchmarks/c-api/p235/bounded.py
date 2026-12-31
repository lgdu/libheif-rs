# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check every YUV and Alpha byte and all reader transfers on both playback passes."""

from itertools import product
from common import LIBS, WORK, check, one, run, save


def compare():
    files = run(WORK / "reader")
    check(len(files) == 2, files)
    for line in files:
        name, total, group = line.split(",")
        check(int(total) > 1 << 20 and (64 << 10) < int(group) < (100 << 10), line)
        for side, version, aliases, kib in product(LIBS, (1, 2), (0, 1), (64, 256)):
            row = one(side, "bounded", name, version, aliases, kib << 10)
            check(row[:7] == ["13/0", "192", "192", "0", "384", "0", "192"], name, row)
            if side == "rust":
                first, peak, calls = map(int, row[7:])
                check(0 < first <= peak <= 6 and calls > 96, name, row)
                if name.endswith(".avifs"):
                    check((first, peak, calls) == (2, 2, 192), name, row)
            yield [name.split(".")[-1], side, version, aliases + 1, kib, total, group, *row]


if __name__ == "__main__":
    save(
        "bounded",
        "codec reader version handles cap_kib packet_bytes max_group_bytes end frames exact prefetched reads partial unique first max_per_call calls_with_reads",
        compare(),
    )
