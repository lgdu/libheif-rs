# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify each packet after paired decoder failures and an intervening blocked reader."""

import csv
from itertools import product
import subprocess


def require(ok, *fields):
    if not ok:
        raise ValueError(fields)


def pauses(run, env, path, reader, api, orders, durations):
    kinds = ["pause"] + (["builtin"] if api == 6 else [])
    for mode in kinds:
        data = subprocess.check_output(
            [run / "decoder", path / "libheif.so.1", str(api), *orders, mode],
            cwd=run,
            env=env,
            timeout=60,
            text=True,
        )
        pending = {
            (version, k, lane, block, stop)
            for version, k, lane, block, stop in product(
                (1, 2), ((1, 2) if mode == "builtin" else (0,)), (0, 1), (0, 3, 6), (0, 1)
            )
            if not (k == 2 and lane)
        }
        for row in csv.reader(data.splitlines()):
            plugin, version, k, lane, block, stop, prefetch = map(int, row[:7])
            pending.remove((version, k, lane, block, stop))
            delivered, faults, parked, reads, partial, opened = map(int, row[8:-2])
            require(api == plugin and not partial and not prefetch, row)
            trace, transfers = row[-2:]
            require(len(transfers) == 2 * reads, row)
            color = "C0C1C2C3C4C5C6"
            both = color + color.replace("C", "A")
            attempt = "CA"[lane] + str(block)
            calls = row[7].split()
            actual = [item.split("=")[1] for item in calls if "=" in item]
            statuses = [item for item in calls if item != "0/0" and "=" not in item]
            end = statuses.pop()
            expected = [
                f"{32 + int(orders[0][i])}.{160 + int(orders[1][i])}.{dt}"
                if k == 0
                else f"{32 + 21 * i}.{192 - 13 * i}.{dt}"
                for i, dt in enumerate(durations)
            ]
            pause = "CA"[lane] + "9"
            if k == 0:
                # C/A mark the owning track. 0..6 are pushed packets, 7 is
                # flush, 8 faults after dequeue, 9 releases the reader.
                first = "C0A0C1C2A1A2C3A3C4C5A4A5C6A6C7C8"
                full = "C0C1C2C3C4C5C6C7A0A1A2A3A4A5A6A7"
                if reader == "rust":
                    at = 2 * (lane * 8 + block)
                    resumed = full[:at] + pause + ("" if stop else full[at:])
                    replay = (full if stop else "") + "A8" + full
                    require(trace == first + resumed + replay, row)
                    extra = both[: both.index(attempt) + 2] if stop else ""
                    require(transfers == first[:28] + extra + both * 2, row)
                    require(
                        (delivered, faults, parked, reads, opened)
                        == (
                            7,
                            3,
                            1,
                            42 + stop * (1 + lane * 7 + block),
                            6 + stop * (lane + int(block > 0)),
                        ),
                        row,
                    )
                    require(
                        statuses == ["6/1000"] + ["2/0"] * stop + ["6/1000"]
                        and end == "13/0"
                        and actual == expected,
                        row,
                    )
                else:
                    require(
                        trace == first
                        and (delivered, faults, parked, reads, opened) == (6, 1, 0, 14, 2),
                        row,
                    )
                    require(statuses == ["6/1000"] and end == "7/0" and actual == expected[:6], row)
            else:
                require(parked == 1 and trace == pause and not faults and not opened, row)
                require(statuses == (["2/0" if reader == "rust" else "2/100"] * stop), row)
                if k == 2:
                    require((reads, delivered, end) == (7 + stop, 7, "13/0"), row)
                    require(transfers == color.replace(attempt, attempt * (1 + stop)), row)
                elif reader == "upstream" and stop:
                    require(reads == 14 and delivered == 6 and end == "7/0" and len(actual) == 6, row)
                else:
                    # An interrupted native decoder may prime the two
                    # lanes at different rates. Each must replay exactly
                    # once from sync, without skipping the failed packet.
                    suffix = transfers[transfers.index(attempt) + 2 :] if stop else transfers
                    require(
                        "".join(sorted(suffix[i : i + 2] for i in range(0, len(suffix), 2)))
                        == both[14:] + color,
                        row,
                    )
                    for id in "CA":
                        require(
                            [suffix[i + 1] for i in range(0, len(suffix), 2) if suffix[i] == id]
                            == list("0123456"),
                            row,
                        )
                    require(
                        delivered == 7 and end == "13/0" and actual == expected,
                        row,
                    )
            yield [
                reader,
                api if k == 0 else 0,
                version,
                ["plugin", "builtin", "raw"][k],
                ["color", "alpha"][lane],
                block,
                stop,
                prefetch,
                delivered,
                faults,
                parked,
                reads,
                partial,
                opened,
                " ".join(statuses),
                end,
                int(delivered == 7 and end == "13/0" and (k == 2 or actual == expected)),
                trace,
                transfers,
                row[7],
            ]
        require(not pending, pending)
