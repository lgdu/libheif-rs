# SPDX-License-Identifier: LGPL-3.0-or-later
"""Track lists and capacity-limited reverse lookups, including repeated targets."""

from common import LIBS, WORK, check, run, client, save


def columns(order, step):
    sources = [i for i in order if i in [91, 41, 77][max(0, step - 2) :]]
    for i in order:
        targets = ""
        if i in sources:
            forward = ["13.31.13", "31.13.13", "31.13"][min(step, 2)] if i == 91 else "31"
            targets = "zzzz=13|cdsc=" + forward
        row = [str(i), targets]
        for incoming in (
            sources if i == 31 else [91] if i == 13 and 91 in sources else [],
            sources if i == 13 else [],
            [],
        ):
            for cap in range(5):
                row.append(".".join(map(str, incoming[:cap])))
        yield ",".join(row)


def compare():
    names = run(WORK / "links")
    check(len(set(names)) == 48)
    for name in names:
        prefix, codec = name.split(".")
        reverse, cover, step = map(int, prefix.split("-")[1:])
        order = [31, 13] + ([77, 41, 91] if reverse else [91, 41, 77])
        # libheif exposes the numeric order of its track map. The Rust
        # directory independently checks on-disk order in links.rs.
        expected = list(columns(sorted(order), step))
        for side in LIBS:
            actual = client(side, "edges", name)
            check(actual == expected, name, side, actual, expected)
        for line in expected:
            track, refs, *groups = line.split(",")
            yield codec, reverse, cover, step, track, refs, groups[4], groups[9], 15


if __name__ == "__main__":
    save(
        "track-links",
        "codec reverse cover step track targets incoming_cdsc incoming_zzzz capacity_checks",
        compare(),
    )
