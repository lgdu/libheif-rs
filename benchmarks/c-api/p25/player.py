# SPDX-License-Identifier: LGPL-3.0-or-later
"""Refragment P24 inputs. Retain both player observations and raw controls."""
from common import WORK, check, run
from open_gop import columns, compare, timeline
from records import save


def panel():
    paths = run("./gops", "--player", timeout=120)
    for path, row in zip(paths, compare(paths), strict=True):
        v, cut = row[3].split("_")
        _, _, flip, cfr, _ = path.split("-")
        source = WORK / f"open-{v[1]}-{flip}-{cfr}-{cut}.mp4"
        start, alpha, n = timeline(source, int(v[1]), int(cfr))
        check(n == row[9] == 28 and sorted(row[7:9]) == ([40, 80] if int(cfr) else [42, 85]),
              path, row[:10])
        check((v == "v1" and start == alpha == 0) or (v == "v0" and [start, alpha] == row[7:9]))
        row[3] = cut
        yield v[1], start, alpha, *row


if __name__ == "__main__":
    save("player", "input_ctts input_color input_alpha " + columns(), panel())
