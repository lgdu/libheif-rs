# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent packet and limit checks with the two extended builds."""
from itertools import product
from math import prod
import os
from pathlib import Path
import subprocess
import zlib

from boxes import Directory, properties
from common import CODECS, LIBS, OK, SAMPLES, WORK, atom, check, fnv, one
from volume import tiled
from public_edit import packets
from records import save

LIMIT, BAD = "6/1000", "2/150"


def call(op, *args):
    results = [one(k, "probe", "base.bin", op, *args) for k in LIBS]
    check(all(r[0] == OK for r in results), op, args, results)
    return results


def attachments():
    message = "<x:xmpmeta>山川</x:xmpmeta>".encode() * 45
    raw, wrapped = [zlib.compress(message, level=6, wbits=w) for w in (-15, 15)]
    for codec, local in product(CODECS, (False, True)):
        for case, data in [
            ("raw", raw), ("wrapped", wrapped), ("raw-trailing", raw + b"!"),
            ("checksum", wrapped[:-1] + bytes([wrapped[-1] ^ 1])),
            ("truncated", wrapped[:-1]), ("wrapped-trailing", wrapped + b"!"),
        ]:
            d = Directory(codec)
            d.image(1)
            d.add(2, b"mime", data, info=b"\0application/rdf+xml\0deflate\0")
            d.link(b"cdsc", 2, 1)
            (WORK / "base.bin").write_bytes(d.encode(local))
            n, size = len(message), len(data)
            decoded = [OK, "-1", str(n), fnv(message)]
            for name, block, total in [
                ("unlimited", 0, 0), ("block-1", n - 1, 0), ("block", n, 0),
                ("live-1", 0, n + size - 1), ("live", 0, n + size),
            ]:
                ref, rust = call("item", 2, 0, block, total)
                # The reference's Deflate reader stops at the first member
                # and its memory check covers the output alone.
                expected = BAD if not case.startswith("raw") else (LIMIT if block == n - 1 else OK)
                want = LIMIT if name.endswith("-1") else (OK if case in ("raw", "wrapped") else BAD)
                for row, status in [(ref, expected), (rust, want)]:
                    check(row[9:] == (decoded if status == OK else [status, "", "", ""]),
                          codec, local, case, name, status, row)
                yield codec, int(local), case, name, size, n, block, total, ref[9], rust[9], ref[-1], rust[-1]


def reuse():
    for codec, local, repeats in product(CODECS, (0, 1), (2, 4, 32)):
        d = Directory(codec)
        d.image(1)
        data = b"abcdef012"
        d.add(2, b"mime", data, info=b"meta\0text/plain\0\0", repeats=repeats)
        d.link(b"cdsc", 2, 1)
        file = d.encode(local)
        (WORK / "base.bin").write_bytes(file)
        packet = b"".join(packets(file)[2])
        check(packet == data * repeats, codec, local)
        n = len(packet)
        for kind, block, total in [("block", n - 1, 0), ("total", 0, n - 1),
                                   ("exact", n, n), ("extra", n + 1, n + 1)]:
            ref, rust = call("item", 2, 1, block, total)
            tail = [OK, "0", str(n), fnv(packet)]
            rejected = [LIMIT, "", "", ""]
            check(ref[9:] == (rejected if kind == "block" else tail), ref)
            check(rust[9:] == (rejected if kind in ("block", "total") else tail), rust)
            yield codec, local, repeats, kind, n, block, total, ref[9], rust[9], ref[-1], rust[-1]


def volumes():
    for codec, axes, alpha in product(CODECS, [(), (2,), (2, 3), (2, 1, 1, 1, 1, 1, 1, 2)], (0, 1)):
        (WORK / "base.bin").write_bytes(tiled(codec, axes, alpha))
        layout = ".".join(map(str, (2, 2, 64, 64, 123, 119, len(axes), *axes)))
        n = 4 * prod(axes)
        for x, y in ((0, 0), (1, 1)):
            reference = None
            for cap in (n - 1, n, n + 1):
                ref, rust = call("tile", 1, x, y, cap)
                check(ref[:4] == [OK, OK, layout, OK] and len(ref[4].split()) == 3 + alpha, ref)
                if reference is None:
                    reference = ref
                check(reference == ref and rust == ([OK, LIMIT] if cap < n else ref), ref, rust)
                yield (codec, layout, alpha, x, y, n, cap, ref[1], rust[1],
                       ref[-1], rust[-1] if cap >= n else "")


def elementary(codec, config, packet):
    if codec == "avif":
        return "obu", config[4:] + packet
    data = bytearray()
    pos = 23
    for _ in range(config[22]):
        count = int.from_bytes(config[pos + 1:pos + 3], "big")
        pos += 3
        for _ in range(count):
            n = int.from_bytes(config[pos:pos + 2], "big")
            pos += 2
            data.extend(b"\0\0\0\1" + config[pos:pos + n])
            pos += n
    check(pos == len(config), "hvcC")
    width = 1 + (config[21] & 3)
    while packet:
        n = int.from_bytes(packet[:width], "big")
        check(0 < n <= len(packet) - width)
        data.extend(b"\0\0\0\1" + packet[width:width + n])
        packet = packet[width + n:]
    return "hevc", data


def mini():
    for codec, full in product(CODECS, (0, 1)):
        check(one("upstream", "compact", codec, 128 if full else 640, 1, "normal.bin") == [OK])
        data = (WORK / "normal.bin").read_bytes()
        packet = b"".join(packets(data)[1])
        props = properties(data)[1]
        kind, config = SAMPLES[codec][:2]
        cfg, = [payload for _, k, payload in props if k == config]
        stream, coded = elementary(codec, cfg, packet)
        flag = subprocess.check_output([
            "ffprobe", "-v", "error", "-f", stream, "-show_entries", "stream=color_range",
            "-of", "default=nk=1:nw=1", "pipe:0"
        ], input=coded, timeout=20).strip().decode()
        check(flag == ("pc" if full else "tv"), codec, full, flag)
        for mode in ("implicit", "explicit", "override"):
            d = Directory(codec)
            entries = []
            for _, k, value in props:
                if k == b"colr":
                    check(value[:4] == b"nclx" and value[-1] >> 7 == full)
                    if mode == "implicit":
                        continue
                    if mode == "override":
                        value = value[:-1] + bytes([value[-1] ^ 128])
                entries.append(atom(k, value))
            d.add(1, kind, packet, entries)
            original = d.encode(False)
            (WORK / "source.bin").write_bytes(original)
            result = one("rust", "write", "borrow", "mini", 1)
            check(result == [OK, "9/5000", "1", OK, "9/5000", OK, "1"], result)
            out = (WORK / "written.bin").read_bytes()
            check(out[8:12] == b"mif3" and out[20:24] == b"mini" and out.endswith(packet), mode)
            observed = (out[24] >> 3) & 1
            check(observed == full ^ (mode == "override"), codec, mode, full, observed)
            reads = []
            for side, path in product(LIBS, ("source.bin", "written.bin")):
                row = one(side, "probe", path, "decode", 1, 0, 0, 99, 99)
                check(row[0] == row[1] == row[3] == row[5] == OK and row[-1], side, row)
                reads.append(row[-1])
            check(len(set(reads)) == 1, codec, full, mode, reads)
            yield codec, mode, full, flag, observed, fnv(packet), *reads


if __name__ == "__main__":
    LIBS.update(upstream=Path(os.environ["P235_X"]), rust=WORK / "exp")
    save("mini", "codec mode full ffprobe mini packet original_input original_mini rust_input rust_mini", mini())
    save("extents", "codec idat repeats check size block total original rust original_bytes rust_bytes", reuse())
    save("xmp", "codec idat case check payload size block total original rust original_bytes rust_bytes", attachments())
    save("tiles", "codec layout alpha x y size cap original rust original_pixels rust_pixels", volumes())
