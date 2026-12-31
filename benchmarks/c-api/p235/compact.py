# SPDX-License-Identifier: LGPL-3.0-or-later
"""Annex O two-box output, item graph, raw planes and metadata in both directions."""

from pathlib import Path
from common import CODECS, LIBS, WORK, OK, Comparison, check, fnv, one
from boxes import boxes

ICC = Path("/usr/share/color/icc/sRGB.icc").read_bytes()
EXIF = bytes.fromhex("0000000645786966000049492a0008000000000000000000")
XMP = "<x:xmpmeta xmlns:x='adobe:ns:meta/'><图像>长江</图像><label/></x:xmpmeta>".encode()


def reference(k, orientation):
    n = 32 if k in (1, 2) else 64

    def at(x, y):
        if orientation >= 5:
            x, y = y, x
        if orientation in (2, 3, 7, 8):
            x = n - 1 - x
        if orientation in (3, 4, 6, 7):
            y = n - 1 - y
        return (x * 7 + y * 11 + 13 + k * 73) & 255

    return fnv(bytes(at(x, y) for y in range(n) for x in range(n)))


def compact(test, codec, writer, flags, orientation):
    out = "compact.bin"
    case = f"{writer}-{flags}-{orientation}"
    check(one(writer, "compact", codec, flags, orientation, out) == [OK], case)
    data = (WORK / out).read_bytes()
    test.load(codec, case, data)
    kinds = [k for k, _ in boxes(data)]
    ids = [1]
    if flags & 1:
        ids.append(2)
    if flags & 4:
        ids.append(6)
    if flags & 8:
        ids.append(7)
    check(data[8:16] == b"mif3" + codec.encode() and kinds == [b"ftyp", b"mini"], case, kinds)
    check(1 + (data[25] & 7) == orientation, case, data[24:26])
    check(test.call("info", 0) == [OK, OK, "1", "1", " ".join(map(str, ids))], case)
    for i in ids:
        row = test.call("item", i, 0, 0)
        check(row[9] == OK and int(row[-2]) > 0, case, row)
        refs = test.call("refs", i)
        check(refs[1] == {1: "", 2: "6175786c.1", 6: "63647363.1", 7: "63647363.1"}[i], case, i)
        if i in (6, 7):
            expected = EXIF if i == 6 else XMP
            check(row[-2:] == [str(len(expected)), fnv(expected)], case, row)
        else:
            test.call("props", i)
    icc = ICC if flags & 2 else b""
    check(test.call("icc", 1)[1:] == [str(len(icc)), fnv(icc)], case)
    for ignore in range(1 + int(orientation > 1)):
        orient = 1 if ignore else orientation
        color = test.raw(1, ignore=ignore)
        for k in range(3 + (flags & 1)):
            check(reference(k, orient) in color[-1], case, k, orient, color)
        if flags & 1:
            check(reference(3, orient) in test.raw(2, ignore=ignore)[-1], case, orient)


def main():
    test = Comparison()
    for codec in CODECS:
        for writer in LIBS:
            for flags in (0, 1, 2, 3, 4, 7, 8, 15):
                compact(test, codec, writer, flags, 1)
            for orientation in range(2, 9):
                compact(test, codec, writer, 15, orientation)
            # Duplicate Exif cannot be collapsed into one attachment.
            path = "duplicate.bin"
            check(one(writer, "compact", codec, 68, 1, path) == [OK], writer)
            data = (WORK / path).read_bytes()
            check(b"mini" not in [k for k, _ in boxes(data)], writer)
            test.load(codec, writer + "-duplicates", data)
            check(test.call("info", 0)[-1] == "1 2 3", writer)
            for i in (2, 3):
                check(test.call("item", i, 0, 0)[-1] == fnv(EXIF), writer)
        # With no declared NCLX, v1.23.7 writes the identical compressed
        # payload but signals limited range in mini. Pin the observed split.
        for writer in LIBS:
            packets = []
            raw = []
            for flags in (256, 384):
                check(one(writer, "compact", codec, flags, 1, "implicit.bin") == [OK], codec)
                data = (WORK / "implicit.bin").read_bytes()
                check((data[8:12] == b"mif3") == (flags == 256), codec)
                if flags == 256:
                    check(bool(data[24] & 8) == (writer == "rust"), codec)
                test.load(codec, f"{writer}-implicit-{flags}", data)
                packets.append(test.call("item", 1, 0, 0)[-2:])
                raw.append(test.raw(1)[-1])
            check(
                packets[0] == packets[1] and (raw[0] == raw[1]) == (writer == "rust"),
                codec,
                writer,
                packets,
                raw,
            )
        # v1.23.7 drops the premultiplied flag on conversion. Preserve the
        # ordinary prem reference so both readers agree on associated Alpha.
        check(one("rust", "compact", codec, 33, 1, "prem.bin") == [OK], codec)
        data = (WORK / "prem.bin").read_bytes()
        check(b"mini" not in [k for k, _ in boxes(data)], codec)
        test.load(codec, "preserve-prem", data)
        check(test.call("refs", 1)[-1] == "7072656d.2", codec)
        check(test.raw(1)[2].endswith(".1.1"), codec)
    test.report("compact")


if __name__ == "__main__":
    main()
