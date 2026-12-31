# SPDX-License-Identifier: LGPL-3.0-or-later
"""Individual and attached metadata APIs with header compression enabled."""

import os
from pathlib import Path
from struct import pack
import zlib
from common import CODECS, OK, LIBS, WORK, Comparison, check, fnv, one, run
from compact import XMP

PAYLOAD = (b"abdcfg\0Q" * 37 + b"\xff\x80") * 12
URI = "urn:example:libheif:fixture"


def tiff(order, value):
    # Include nonzero inline padding and a separate ExifIFD. MakerNote bytes
    # deliberately resemble a TIFF with another Orientation entry.
    maker = b"vendor\x00II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0"

    def p(fmt, *v):
        return pack(order + fmt, *v)

    fields = (
        (b"II" if order == "<" else b"MM")
        + p("HIH", 42, 8, 3)
        + p("HHIHH", 0x112, 3, 1, value, 0xCEFA)
        + p("HHII", 0x8769, 4, 1, 50)
        + p("HHII", 0xC701, 4, 1, 0x01234567)
        + p("I", 0)
        + p("HHHIII", 1, 0x927C, 7, len(maker), 68, 0)
    )
    check(len(fields) == 68)
    return b"Exif\0\0" + fields + maker


def authored(test, codec, writer, op, data=PAYLOAD, method=0):
    (WORK / "input.dat").write_bytes(data)
    check(one(writer, "attachments", codec, op, "input.dat", "attached.bin", method) == [OK])
    file = (WORK / "attached.bin").read_bytes()
    test.load(codec, f"{writer}-{op}-{method}", file)
    return file


def access(test, i, expected, method=0, name="", mime=None, uri=None, limit=0, recover=False):
    encoding = {0: "", 3: "deflate", 4: "compress_zlib", 5: "br"}[method]
    raw = test.call("item", i, 1, limit)
    kind = b"mime" if mime else b"uri " if uri is not None else b"Exif"
    check(
        raw[1:7]
        == [
            kind.hex(),
            "1" if i < 6 else "0",
            name,
            mime or "-",
            encoding if mime else "-",
            uri if uri is not None else "-",
        ],
        test.case,
        raw,
    )
    check(raw[9:11] == [OK, str(method)], test.case, i, raw)
    check(test.call("refs", i)[1] == "63647363.1", test.case, i)
    reject = 0 < limit < len(expected)

    def recovered(a, b):
        return a[9:] == ["2/150", "", "", ""] and a[:9] == b[:9]

    def recovered_block(a, b):
        return a[5:] == ["0", "2/150"] and a[:5] == b[:5]

    item = test.call("item", i, 0, limit, difference=recovered if recover else None)
    block = test.call("attachment", i, limit, difference=recovered_block if recover else None)
    check(
        str(i) in block[1].split() and block[2:5] == [kind.decode(), mime or "", uri or ""],
        test.case,
        block,
    )
    if reject:
        check(
            item[9:] == ["6/1000", "", "", ""] and block[5:] == ["0", "6/1000"],
            test.case,
            i,
            item,
            block,
        )
    else:
        check(item[9:] == [OK, "-1", str(len(expected)), fnv(expected)], test.case, item)
        check(block[5:] == [str(len(expected)), OK, fnv(expected)], test.case, block)
    if not method:
        check(raw[-2:] == [str(len(expected)), fnv(expected)], test.case, i, raw)
    return int(raw[-2])


def xmp(test, codec, writer):
    mime = "application/rdf+xml"
    for m in (0, 1, 3, 4, 5):
        data = authored(test, codec, writer, "xmp", XMP, m)
        method = 0 if m == 1 or (m == 5 and writer == "upstream") else m
        wrapped = writer == "upstream" and method == 3
        n = access(test, 2, XMP, method, mime=mime, recover=wrapped)
        if m in (3, 4):
            payload = data[-n:]
            check(zlib.decompress(payload, 15 if wrapped or m == 4 else -15) == XMP, test.case)
            if wrapped:
                check(payload.startswith(b"\x78\x9c"))
                # Deliberate checksum mismatch. A failed retry cannot return
                # the candidate stream or use a less restrictive budget.
                test.load(codec, writer + "-checksum", data[:-1] + bytes([data[-1] ^ 1]))
                check(test.call("item", 2, 0, 0)[9] == "2/150")
                check(test.call("attachment", 2, 0)[5:] == ["0", "2/150"])
    for flags in (24, 27, 31):
        check(one(writer, "compact", codec, flags, 1, "mixed.bin") == [OK])
        data = (WORK / "mixed.bin").read_bytes()
        test.load(codec, f"{writer}-compact-{flags}", data)
        check((data[8:12] == b"mif3") == (flags != 31), test.case)
        access(test, 4 if flags == 31 else 7, XMP, 3, mime=mime, recover=writer == "upstream")


def main():
    LIBS.update(upstream=Path(os.environ["P235_X"]), rust=WORK / "exp")
    test = Comparison()
    for codec in CODECS:
        for writer in LIBS:
            for order in ("<", ">"):
                data = tiff(order, 6)
                authored(test, codec, writer, "exif", data)
                test.case += order
                access(test, 2, b"\0\0\0\x06" + data)
                run(WORK / "exif")
                test.load(codec, test.case + "-edited", (WORK / "oriented.bin").read_bytes())
                access(test, 2, b"\0\0\0\x06" + tiff(order, 3))
            authored(test, codec, writer, "descriptions")
            check(
                test.call("descriptions", 1)
                == [OK, "en-GB", "3", "zh|camera|第一项|legacy", "zh|camera|第二项|second", "|camera||"]
            )
            authored(test, codec, writer, "uri")
            # The v1.23.7 generic helper omits item_uri_type when writing.
            access(test, 2, PAYLOAD, name="same", uri="" if writer == "upstream" else URI)
            access(test, 3, PAYLOAD, name="same", uri=URI)
            access(test, 4, PAYLOAD, name="same", mime="application/octet-stream")
            authored(test, codec, writer, "mime")
            for method in (3, 4, 5):
                for limit in (0, len(PAYLOAD), len(PAYLOAD) - 1):
                    access(
                        test,
                        method - 1,
                        PAYLOAD,
                        method,
                        name="measurement",
                        mime="application/octet-stream",
                        limit=limit,
                    )
            xmp(test, codec, writer)
    test.report("attachments")


if __name__ == "__main__":
    main()
