# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent sample table for the two FATE IDR/P pairs and their P23 exports."""
from hashlib import sha256
from pathlib import Path
from struct import iter_unpack, unpack, unpack_from
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "p221"))
from physical import boxes, child, words  # noqa: E402
from cold_seek import check  # noqa: E402


def mapping(path):
    data = path.read_bytes()
    mdia = child(child(child(data, b"moov"), b"trak"), b"mdia")
    check(unpack_from(">I", child(mdia, b"mdhd"), 12)[0] == 25, path, "media clock")
    t = child(child(mdia, b"minf"), b"stbl")
    stsd = child(t, b"stsd")
    entries = []
    for tag, _, desc in boxes(stsd[8:]):
        check(tag in (b"hvc1", b"hev1"), path, tag)
        w, h = unpack_from(">HH", desc, 24)
        entries.append((tag.decode(), w, h, child(desc[78:], b"hvcC")))
    check(stsd[:8] == words(0, len(entries)), path, "stsd")
    output = []

    def push(offset, size, idx, key):
        check(1 <= idx <= len(entries) and 0 < size <= len(data)-offset, path, offset, size)
        check(key == (len(output) % 2 == 0), path, "IDR")
        output.append((idx, entries[idx-1], data[offset:offset+size]))

    sizes = child(t, b"stsz")
    _, fixed, total = unpack_from(">III", sizes)
    check(not fixed and len(sizes) == 12 + 4*total, path)
    if total:
        check(child(t, b"stts") == words(0, 1, total, 1), path)
        chunks = child(t, b"stco")
        runs = list(iter_unpack(">III", child(t, b"stsc")[8:]))
        sync = {v[0] for v in iter_unpack(">I", child(t, b"stss")[8:])}
        for i, (offset,) in enumerate(iter_unpack(">I", chunks[8:]), 1):
            _, count, idx = next(run for run in reversed(runs) if run[0] <= i)
            for _ in range(count):
                n = unpack_from(">I", sizes, 12 + 4*len(output))[0]
                push(offset, n, idx, len(output) + 1 in sync)
                offset += n
        check(len(output) == total, path)
    else:
        for tag, base, moof in boxes(data):
            if tag != b"moof":
                continue
            traf = child(moof, b"traf")
            flags, track, idx = unpack(">III", child(traf, b"tfhd"))
            check((flags, track) == (0x20002, 1), path)
            check(unpack(">IQ", child(traf, b"tfdt")) == (1 << 24, len(output)), path)
            trun = child(traf, b"trun")
            fields, count, offset = unpack_from(">IIi", trun)
            check(fields == 0x701 and len(trun) == 12+12*count, path)
            for dt, n, sample in iter_unpack(">III", trun[12:]):
                check(dt == 1, path)
                push(base+offset, n, idx, not sample & 0x10000)
                offset += n
    check(len(output) == (4 if path.suffix == ".mov" else 12), path)
    for i, (idx, (codec, _, _, _), _) in enumerate(output):
        check(idx == (1 if codec == "hev1" else i // 2 % 2 + 1), path, idx, i)
    return output


def identifier(data):
    return sha256(data).hexdigest()[:12]


def primary_units(sample):
    i, (_, _, _, config), packet = sample
    n = (config[21] & 3) + 1
    while packet:
        size = int.from_bytes(packet[:n], "big")
        nal = packet[n:n+size]
        check(len(nal) == size and size >= 2, i)
        if nal[0] >> 1 & 63 < 32:
            yield nal
        packet = packet[n+size:]
