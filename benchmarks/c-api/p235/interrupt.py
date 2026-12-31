# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay each layer's admission error at the smallest Rust budget that permits a single decode."""

from common import CODECS, LIBS, OK, check, client, one, save

LIMIT = "6/1000"
CANCEL = "12/0"
ERROR = "7/0"
EMPTY = "0" * 16
REPEAT = 3


def minimum(f):
    lo, hi = 1, 1 << 20

    def check_cap(n):
        status = one("rust", "interrupt", f, 0, n, 0)[3]
        check(status in (LIMIT, OK), n, status)
        return status == OK

    while lo < hi:
        n = (lo + hi) // 2
        if check_cap(n):
            hi = n
        else:
            lo = n + 1
    check(check_cap(lo) and not check_cap(lo - 1), f, lo)
    return lo


def main():
    rows = []
    for c in CODECS:
        f = "view-0." + c
        cap = minimum(f)
        ref = one("upstream", "interrupt", f, 0, 0, 0)[-1]
        check(ref != EMPTY, c)
        for side in LIBS:
            # libheif's native worker allocations depend on overlap. Avoid
            # inducing unrelated refusals on the original implementation.
            budget = cap if side == "rust" else 1 << 20
            for workers in (0, 4):
                records = iter(
                    a.split(",") for a in client(side, "interrupt", f, workers, budget, REPEAT)
                )
                control = next(records)
                check(
                    control[3:9] == [OK, "8", "2", "2", "8", "0"] and control[-1] == ref,
                    c,
                    side,
                    control,
                )
                for mode, name in enumerate(("cancel", "codec", "both"), 1):
                    for point in (1, 4, 5, 8):
                        observed = []
                        for i in range(REPEAT):
                            row = next(records)
                            check(row[:3] == list(map(str, (mode, point, i))), row)
                            status = row[3]
                            polls, starts, ends, done, errors, calls = map(int, row[4:10])
                            # A transient de265_decode failure may be consumed on
                            # the next upstream receive call during flush.
                            flush = c == "heic" and side == "upstream" and mode > 1
                            want = CANCEL if mode == 1 else ERROR
                            if flush:
                                want = OK if mode == 2 else CANCEL
                            check(status == want, c, side, workers, row, want)
                            check(row[-1] == (ref if status == OK else EMPTY), c, side, row)
                            check(errors == int(mode > 1) and starts - ends == int(status == ERROR), row)
                            check(polls >= point and (not mode & 1 or polls == point), row)
                            check(done <= polls and calls > 0, row)
                            observed.append([i, status, polls, starts, ends, done, errors, calls])
                        retry = next(records)
                        check(retry == ["retry", OK, ref], c, side, retry, ref)
                        rows.extend(
                            [c, side, workers, budget, name, point, *entry, retry[-1]]
                            for entry in observed
                        )
                held = next(records)
                check(held == ["held", LIMIT if side == "rust" else OK, OK, ref], c, side, held)
                check(not list(records))
    save(
        "interrupt",
        "codec library workers budget request poll repeat status polls begins ends completed injected codec_calls retry",
        rows,
    )


if __name__ == "__main__":
    main()
