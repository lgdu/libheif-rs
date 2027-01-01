# SPDX-License-Identifier: LGPL-3.0-or-later
"""Synchronous and deliberately out-of-order tile completion with a v6 decoder."""
from functools import cache
from itertools import product
import os
from pathlib import Path

from boxes import Directory, grid, ispe, pixi
from common import CODECS, LIBS, SAMPLES, WORK, atom, check, one
from records import save


@cache
def fixture(codec, direct=False, rotate=False):
    kind, config = SAMPLES[codec][:2]
    d = Directory(codec)
    for i, suffix in enumerate(("", "b"), 2):
        base = f"420{suffix}.{codec}"
        payload = (WORK / (base + ".packet")).read_bytes()
        header = (WORK / (base + ".config")).read_bytes()
        props = [ispe(64, 64), pixi(8, 8, 8), atom(config, header)]
        if rotate:
            props.append(atom(b"irot", b"\1"))
        d.add(1 if direct else i, kind, payload, props)
        if direct:
            break
    if not direct:
        grid(d, 1, 2, 1, 128, 64, 2, 3, bits=(8, 8, 8))
    path = WORK / f"ordered-{int(direct)}-{int(rotate)}.{codec}"
    path.write_bytes(d.encode())
    return path, WORK / f"420b.{codec}.packet"


def compare(codec, dynamic, threads, strict, fail, limit, stop, release, extra=0, rotate=False):
    up = Path(os.environ["P25_REF_ON" if dynamic else "P235_REF"])
    rs = Path(os.environ["P25_RUST_ON" if dynamic else "P25_RUST_OFF"])
    module = WORK / "ordered.so" if dynamic else ""
    args = (*fixture(codec, 1 <= extra <= 3, rotate), threads, strict, fail, limit, stop, module, release)
    LIBS.update(upstream=up, rust=rs)
    return [one(side, "ordered", *args, int(side == "upstream"), extra) for side in LIBS]


def model(threads, strict, fail, limit, stop, upstream):
    # Compute from the submitted slots, independent of either implementation.
    fatal = fail if strict else (1 << (limit - 1) if limit else 0)
    count = 1 if stop == 1 or (not threads and fatal & 1) else 2
    fatal &= (1 << count) - 1
    status, warning, blank = "0/0", "0/0", -1
    if fatal:
        first = 1 if fatal & 1 else 2
        status = "6/1000" if limit == first else f"7/{99 + first}"
    elif stop:
        status = "12/0"
    elif fail == 3:
        # In permissive mode with no surviving tile libheif returns
        # warnings.front(). Rust uses the first submitted failed tile.
        status = "7/101" if upstream and threads else "7/100"
    else:
        blank = 1
        if fail:
            warning = f"7/{99 + fail}"
    return list(map(str, (status, count, 1, count - fatal.bit_count(), int(not fatal),
                          1, count - 1, count, warning, blank)))


def local_warnings():
    labels = ("", "coded", "rgb", "flush-error", "grid", "grid-local")
    rows = []
    for codec, dyn, threads, extra in product(CODECS, range(2), (0, 2), range(1, 6)):
        for turn in range(2 if extra <= 2 else 1):
            key = (codec, dyn, threads, labels[extra], turn)
            a, b = compare(codec, dyn, threads, 0, 0, 0, 0, 0, extra, turn)
            # Warnings belong to the decoded image. Colour conversion
            # and rotation preserve them. Grid children keep their own.
            flag = "2/101" if extra <= 2 else "0/0"
            sessions = 1 + int(extra >= 4)
            for up, got in [(True, a), (False, b)]:
                status = "7/100" if extra == 3 and not up else "0/0"
                check(got[:10] == [status, "0", "0", "0", "0", "1", str(sessions - 1),
                                   str(sessions), flag, "1" if extra >= 4 else "-1"], key, up, got)
                check(got[12:14] == ["1", "1"], got)
            rows.append((*key, a[0], b[0], a[8], b[8], b[7], int(a[:10] == b[:10])))
    save("local", "codec dynamic threads case rotated upstream rust upstream_warning rust_warning "
         "freed same_result", rows)


def main():
    rows = []
    variants = [(0, 0), (1, 0), (1, 1)]
    errors = [(0, 0), (1, 0), (2, 0), (3, 0), (1, 1), (2, 2), (3, 1), (3, 2)]
    for codec, (dyn, release), workers, strict, (fail, limit), stop in product(
        CODECS, variants, (0, 2), range(2), errors, range(3)
    ):
        args = (codec, dyn, workers, strict, fail, limit, stop, release)
        a, b = compare(*args)
        for upstream, got in [(True, a), (False, b)]:
            expected = model(workers, strict, fail, limit, stop, upstream)
            check(got[:10] == expected, args, upstream, got, expected)
            # Ignore the upstream loader's final mapping residency across
            # libc builds. Require one cleanup after the last session in both.
            if dyn and upstream:
                check(got[10:14] == ["0", "1", "1", "1"] and got[14] in ("0", "1"), args, got)
            else:
                events = [1, 0, 1, 1, 0] if dyn else [0, -1, 1, 1, -1]
                check(got[10:] == list(map(str, events)), args, got)
        rows.append((*args, a[0], b[0], *b[1:10], a[10], b[10], b[11], *b[12:],
                     int(not release), int(a[:10] == b[:10])))
    save("ordered", "codec dynamic threads strict failed_mask limit_tile cancel_poll unload_in_decode "
         "upstream rust polls begin completed end left right freed warning cleared "
         "upstream_early_cleanup rust_early_cleanup rust_mapped init cleanup rust_final_mapping "
         "retry same_result", rows)


if __name__ == "__main__":
    local_warnings()
    main()
