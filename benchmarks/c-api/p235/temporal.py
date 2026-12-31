# SPDX-License-Identifier: LGPL-3.0-or-later
"""Two temporal layers, two positions of the sequence header and two a1op selections."""

from struct import pack
from boxes import Directory, ispe, pixi
from common import LIBS, OK, WORK, atom, check, fnv, one, run, save


def inputs(data, config, op, size=64):
    check(data[:3] == bytes([18, 0, 10]) and data[3] < 128, data[:4])
    end = 4 + data[3]
    seq = data[2:end] if config else b""
    item = data[:2] + data[end:] if config else data
    d = Directory("avif")
    d.add(
        1,
        b"av01",
        item,
        [
            ispe(size, size),
            pixi(8, 8, 8),
            atom(b"av1C", bytes([0x81, 0, 12, 0]), seq),
            atom(b"a1op", bytes([op])),
            atom(b"colr", b"nclx", pack(">HHHB", 1, 13, 6, 128)),
        ],
        essential=(3,),
    )
    return d.encode()


def main():
    trace = run(WORK / "temporal")
    check(trace == ["0,259,0,1,0,1", "1,257,0,0"], trace)
    stream = (WORK / "temporal.obu").read_bytes()

    def yuv(op, i):
        data = (WORK / f"dav1d-{op}-{i}.yuv").read_bytes()
        check(len(data) == 6144, op, i)
        return data

    check(len({yuv(0, i) for i in range(4)}) == 4, "duplicate presentations")
    for i in range(2):
        check(yuv(0, i * 2) == yuv(1, i), i)
    previews = []
    for cfg in (0, 1):
        for op in (0, 1, 2):
            path = WORK / f"temporal-{cfg}-{op}.avif"
            path.write_bytes(inputs(stream, cfg, op))
            for strict, cap in ((0, 0), (1, 0), (0, 3), (0, 4)):
                fields = []
                for side in LIBS:
                    out = WORK / "preview.yuv"
                    out.write_bytes(b"")
                    entry = one(side, "probe", path, "decode", 1, strict, 0, 99, 99, out, cap)
                    check(entry[0] == entry[1] == entry[3] == OK, entry)
                    if entry[5] == OK:
                        check(yuv(0, 0) == out.read_bytes(), cfg, op, strict, cap, side)
                    fields.append(entry)
                a, b = fields
                wanted = "4/0" if op == 2 or strict else "6/1000" if cap == 3 else OK
                check(
                    a[5] == OK and b[5] == wanted and (wanted != OK or a == b),
                    cfg,
                    op,
                    strict,
                    cap,
                    a,
                    b,
                )
                previews.append((cfg, op, strict, cap, a[5], b[5], fnv(yuv(0, 0))))
    frames = []
    for line in run(WORK / "temporal-rs"):
        cfg, op, i, threads, tid = map(int, line.split(","))
        check(tid == (0 if op else i % 2), line)
        frames.append((cfg, op, i, threads, tid, fnv(yuv(op, i))))
    check(len({r[:4] for r in frames}) == len(frames) == 24, frames)
    save("temporal", "config point frame threads temporal_id dav1d", frames)
    save("preview", "config point strict limit upstream rust dav1d", previews)


if __name__ == "__main__":
    main()
