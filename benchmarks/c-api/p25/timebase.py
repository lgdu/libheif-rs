# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare native track clocks against stts, two VUIs and a rate-matched encoder."""
from itertools import product
from struct import iter_unpack, unpack_from

from boxes import boxes, part
from common import LIBS, WORK, check
from movie_alpha import call, digest, plane, vui
from records import save


def tables(path, hz, expected):
    tracks = [t for k, t in boxes(part(path.read_bytes(), b"moov")) if k == b"trak"]
    check(len(tracks) == 2, path)
    for track in tracks:
        mdia = part(track, b"mdia")
        header = part(mdia, b"mdhd")
        wide = header[0]
        check(wide in (0, 1))
        clock, total = unpack_from(">IQ" if wide else ">II", header, 20 if wide else 12)
        table = part(part(part(mdia, b"minf"), b"stbl"), b"stts")
        check(unpack_from(">II", table) == (0, len(table) // 8 - 1))
        samples = []
        for count, delta in iter_unpack(">II", table[8:]):
            check(0 < count <= 3)
            samples += [delta] * count
        check((clock, total, samples) == (hz, sum(expected), expected), path, clock, total, samples)


def test(hz, first, step, lossless):
    args = [hz, first, step]
    dt = [first + i * step for i in range(3)]
    pixels, clocks = {}, {}
    for label in (*LIBS, "control"):
        inv = int(label == "control")
        writer = "upstream" if inv else label
        path = WORK / f"fps-{label}.heic"
        call(writer, path, inv, 0, 50, -1, 2 if lossless else 0, *args)
        tables(path, first if inv else hz, [hz]*3 if inv else dt)
        a, b = [call(reader, path, inv, *args) for reader in LIBS]
        check(a == b and len(a) == 30720, label, args, "C readers disagree")
        pixels[label] = a
        clocks[label] = [vui(path, lane) for lane in (0, 1)]
        rate = f"{first}/{hz}" if label == "upstream" else f"{hz}/{first}"
        check(clocks[label] == [rate, rate], label, args, clocks[label])
    for n in range(3):
        for lane, (name, start, end, components) in enumerate((
            ("color", 0, 6144, [0, 1, 2]), ("alpha", 6144, 10240, [3]),
        )):
            ref = b"".join(plane(n, i) for i in components)
            up, rs, control = (p[n*10240 + start:n*10240 + end] for p in pixels.values())
            check(rs == control, args, name, n, "rate control")
            if lossless:
                check(up == rs == ref, args, name, n)
            yield (hz, first, step, int(lossless), n, name, sum(dt[:n]), dt[n], len(ref),
                   *(r[lane] for r in clocks.values()), int(rs == up), int(rs == control),
                   int(rs == ref), digest(up), digest(rs), digest(control))


def rows():
    for (hz, first), variable, lossless in product(
        [(25, 1), (1000, 40), (24000, 1001), (30000, 1001), (60000, 1001), (90000, 3003)],
        [False, True], [False, True]
    ):
        yield from test(hz, first, int(variable), lossless)


if __name__ == "__main__":
    save("timebase", "timescale first step lossless frame plane pts duration bytes upstream_vui rust_vui "
         "control_vui same rate_control_match exact upstream_sha256 rust_sha256 control_sha256", rows())
