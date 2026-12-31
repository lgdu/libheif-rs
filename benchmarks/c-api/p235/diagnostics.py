# SPDX-License-Identifier: LGPL-3.0-or-later
"""Line-level C dumps for unfragmented files and independent checks for track runs."""

import json
from struct import pack, unpack_from
from hashlib import sha256
from boxes import boxes, part, Directory
from common import LIBS, CODECS, OK, WORK, atom, one, run, check, save

UUID = atom(b"uuid", bytes(range(16)), b"metadata")
UNKNOWN = atom(b"xyz!", b"unknown")


def mixed(data):
    (ftyp, moov, a, b, c, d) = list(boxes(data))
    init = atom(*ftyp) + atom(*moov)
    out = bytearray(init)
    for i, (moof, mdat) in enumerate(((a[1], b[1]), (c[1], d[1]))):
        head = part(moof, b"mfhd")
        traf = part(moof, b"traf")
        duration, size, flags = unpack_from(">III", part(traf, b"trun"), 12)
        assert size == len(mdat)

        def fragment(base):
            tfhd = atom(
                b"tfhd", pack(">IIQI", 1 | (8 if not i else 16), 1, base, duration if not i else size)
            )
            trun = atom(
                b"trun",
                pack(">IIII", 0x400 | (0x100 if i else 0x200), 1, duration if i else size, flags),
            )
            return atom(
                b"moof",
                atom(b"mfhd", head),
                atom(b"traf", tfhd, atom(b"tfdt", part(traf, b"tfdt")), trun),
            )

        out.extend(fragment(len(out) + len(fragment(0)) + 8))
        out.extend(atom(b"mdat", mdat))
    return bytes(out)


def compare(codec, label, data):
    (WORK / "diagnostic.bin").write_bytes(data)
    pair = []
    for side in LIBS:
        check(
            one(side, "probe", "diagnostic.bin", "boxes", 0, "diagnostic.txt") == [OK, "ok"], label, side
        )
        pair.append((WORK / "diagnostic.txt").read_bytes())
    if pair[0] != pair[1]:
        import difflib

        raise ValueError(
            codec,
            label,
            list(difflib.unified_diff(*(p.splitlines() for p in map(bytes.decode, pair)), n=0))[:12],
        )
    return (codec, label, "1.23.7", len(pair[0].splitlines()), sha256(pair[0]).hexdigest(), 0, 0, 0, 0)


def fragment(codec, kind, data):
    path = "fragment.bin"
    (WORK / path).write_bytes(data + UUID + UNKNOWN)
    check(one("upstream", "probe", path, "boxes", 0, "rejected.txt") == ["2/0", ""], codec, kind)
    check(one("rust", "probe", path, "boxes", 0, "diagnostic.txt") == [OK, "ok"])
    result = (WORK / "diagnostic.txt").read_text()
    check(result.count("| | Box: trun ----- (Track Run)") == 2)
    check(
        "Box: 00010203-0405-0607-0809-0a0b0c0d0e0f -----\nsize: 32   (header size: 24)\ndata: 0000: 6d 65 74 61 64 61 74 61"
        in result
    )
    check("Box: xyz! -----\nsize: 15   (header size: 8)\ndata: 0000: 75 6e 6b 6e 6f 77 6e" in result)
    info = json.loads(
        "\n".join(
            run(
                "ffprobe",
                "-v",
                "error",
                "-show_entries",
                "stream=time_base,duration_ts:packet=pts,dts,pos,size",
                "-of",
                "json",
                path,
            )
        )
    )
    (stream,) = info["streams"]
    check(stream["time_base"] == "1/1000" and int(stream["duration_ts"]) == 118, stream)
    index = 0
    values = []
    for i, (moof, packet) in enumerate(
        zip((p for k, p in boxes(data) if k == b"moof"), info["packets"], strict=True)
    ):
        pos = data.index(moof, index) - 8
        index = pos + 8 + len(moof)
        traf = part(moof, b"traf")
        size = int(packet["size"])
        pts = int(packet["pts"])
        offset = int(packet["pos"])
        dt = (47, 118)[i] - pts
        check(
            (pts, dt) == [(0, 47), (47, 71)][i] and int(packet["dts"]) == pts and offset == index + 8,
            packet,
            index,
        )
        s = result.split("Box: moof ----- (Movie Fragment)")[i + 1]
        for line in [
            f"size: {8 + len(moof)}   (header size: 8)",
            f"| sequence number: {i + 1}",
            f"| size: {8 + len(traf)}   (header size: 8)",
            f"| | base media decode time: {pts}",
            f"| | size: {8 + len(part(traf, b'trun'))}   (header size: 12)",
            "| | sample count: 1",
        ]:
            check(line in s.splitlines(), line)
        if kind == "relative":
            check(
                f"| | data offset: {offset - pos}" in s
                and f"| | [0] duration={dt} size={size} flags=33554432" in s
            )
        else:
            check(f"| | base data offset: {offset}" in s)
            default, inline = (
                (("duration", dt), ("size", size)) if not i else (("size", size), ("duration", dt))
            )
            check(f"| | default sample {default[0]}: {default[1]}" in s)
            check(f"| | [0] {inline[0]}={inline[1]} flags=33554432" in s)
        values.extend([offset, size])
    check(len(values) == 4)
    return (
        codec,
        kind,
        "FFmpeg",
        len(result.splitlines()),
        sha256(result.encode()).hexdigest(),
        *values,
    )


def main():
    rows = []
    for codec in CODECS:
        rows.append(compare(codec, "movie", (WORK / ("short." + codec)).read_bytes()))
        d = Directory(codec)
        d.image(1, UUID, UNKNOWN)
        rows.append(compare(codec, "unknown", d.encode()))
        for flags in (15, 143):
            check(one("rust", "compact", codec, flags, 5, "still.bin") == [OK])
            rows.append(
                compare(codec, "mini" if flags == 15 else "regular", (WORK / "still.bin").read_bytes())
            )
        data = (WORK / ("fragments." + codec)).read_bytes()
        rows.append(fragment(codec, "relative", data))
        rows.append(fragment(codec, "absolute", mixed(data)))
    save("diagnostics", "codec case reference lines dump_sha256 offset0 bytes0 offset1 bytes1", rows)


if __name__ == "__main__":
    main()
