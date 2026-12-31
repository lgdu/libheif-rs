# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reopen imported files after a failed v1 callback, a retry and a path error."""
import os
from struct import pack
from boxes import Directory, boxes, group, layer, part, properties
from common import CODECS, LIBS, OK, WORK, atom, check, fnv, one, run
from edits import movie
from panels import save

COMPRESSED = bool(os.getenv("P24_HEADER"))
XMP = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'/>"
ERROR = "9/5000"
SOURCE = WORK / "source.bin"
WRITTEN = WORK / "written.bin"
SINK = WORK / "stream.bin"


def fixtures(codec):
    d = Directory(codec)
    for i in [1, 2]:
        layer(d, i, "420" if i == 1 else "420b", atom(b"clli", pack(">HH", 1000, 400)),
              atom(b"q024", b"optional\0\xff"), visible=True)
    d.link(b"q024", 2, 1)
    for idat in [False, True]:
        kind = "idat" if idat else "mdat"
        raw = d.encode(idat)
        yield kind, raw, "edit", 2
        yield kind, raw, "restore", 2
        yield kind, raw, "copy", 1
        many = Directory(codec)
        many.image(1)
        many.add(2, b"mime", b"x" * 100, repeats=32, info=b"\0text/plain\0\0")
        many.link(b"cdsc", 2, 1)
        yield kind + "-aliases", many.encode(idat), "limit", 1
        yield kind + "-aliases", many.encode(idat), "brand", 1
        # Move only the unselected attachment beyond its enclosing box.
        bad = many.encode(idat)
        span = pack(">II", many.items[2][1][0] - 3, 100)
        bad = bad.replace(span * 32, span * 31 + pack(">II", len(bad) + 1, 100))
        check(bad != many.encode(idat))
        yield kind + "-range", bad, "reject", 1
    d.groups = [group(b"altr", 3, [1, 2])]
    yield "shared-group", d.encode(), "edit", 2
    yield "open-end", d.encode(False).replace(pack(">I4s", len(d.data) + 8, b"mdat"),
                                              bytes(4) + b"mdat"), "brand", 1
    yield "late-meta", movie(codec), "edit", 1
    for tag, name, action, target in [
        ("track", "short", "brand", 0),
        ("moof", "fragments", "brand", 0),
        ("multi", "links-0-1-2", "edit", 1),
        ("multi-moof", "multifrag", "edit", 1),
    ]:
        yield tag, (WORK / f"{name}.{codec}").read_bytes(), action, target
    for tag, flags, action in [
        ("implicit", 384, "mini"), ("prem", 161, "mini"),
        ("mini", 0, "copy"), ("mini", 0, "xmp"), ("mini", 256, "brand"),
    ]:
        check(one("rust", "compact", codec, flags, 1, "small.bin") == [OK])
        yield tag, (WORK / "small.bin").read_bytes(), action, 1


def probe(side, path, op, i, *args):
    return one(side, "probe", path.name, op, i, *args)


def decode(side, path, i):
    fields = probe(side, path, "decode", i, 0, 0, 99, 99)
    check(fields[0] == fields[1] == fields[3] == fields[5] == OK and fields[-1], fields)
    return fields[-1]


def verify(case, mode, target, data, new, readers):
    if mode in ("copy", "restore"):
        check(new == data, case, mode)
    if mode in ("brand", "edit"):
        check(part(new, b"ftyp")[8:].count(b"p024") == 1, case)
    if mode == "mini":
        check((new[8:12] == b"mif3") == (case == "implicit"), case)
    if mode == "edit":
        before, after = properties(data), properties(new)
        if target == 2:
            check(before[1] == after[1], case)
            check(probe("rust", WRITTEN, "refs", 2)[1] == "71303234.1", case)
        changed = {b"clli", b"pasp"}
        for k in changed:
            check(sum(t == k for _, t, _ in after[target]) == 1, case)
        check([p for p in before[target] if p[1] not in changed] ==
              [p for p in after[target] if p[1] not in changed], case)
        props = {t: p for _, t, p in after[target]}
        check(props[b"clli"] == pack(">HH", 1250, 375) and props[b"pasp"] == pack(">II", 8, 7))
        if case == "shared-group":
            check(part(part(data, b"meta")[4:], b"grpl") == part(part(new, b"meta")[4:], b"grpl"))
    if new[8:12] != b"mif3" and data[8:12] != b"mif3":
        media = lambda f: [p for k, p in boxes(f) if k in (b"mdat", b"moof")]
        check(media(data) == media(new), case)
    tracks, packets = 0, 0
    if any(t == b"moov" for t, _ in boxes(data)):
        (result,) = run("./write-rs")
        tracks, packets = map(int, result.split(","))
        check((tracks, packets) == ((5, 6) if case.startswith("multi") else (1, 2)), case)
    if not target:
        return tracks, packets, "-"
    pixels = decode("rust", SOURCE, target)
    for side in readers:
        info = probe(side, WRITTEN, "info", 0)
        check(info[:2] == [OK, OK], side, case, info)
        check(decode(side, WRITTEN, target) == pixels, side, case, target)
        if mode in ("edit", "xmp"):
            check(info[2] == str(target), info)
            x = int(info[4].split()[-1])
            if case == "shared-group":
                check(x == 4)
            raw = probe(side, WRITTEN, "item", x, 1, 0)
            label, code = ("deflate", "3") if COMPRESSED else ("", "0")
            check(raw[1] == b"mime".hex() and raw[4:6] == ["application/rdf+xml", label]
                  and raw[9:11] == [OK, code], case, side, raw)
            metadata = probe(side, WRITTEN, "attachment", x, 0)
            check(metadata[-3:] == [str(len(XMP)), OK, fnv(XMP)], side, case, metadata)
            check(probe(side, WRITTEN, "refs", x)[1] == f"63647363.{target}", side, case)
    return tracks, packets, pixels


def exercise(codec, case, data, action, target):
    SOURCE.write_bytes(data)
    rejected = action in ("limit", "reject")
    for method in ["file", "copy", "borrow", "reader"]:
        ref = one("upstream", "write", method, action, target)
        if case in ("moof", "multi-moof"):
            check(ref == ["2/0", ""], case, ref)
        else:
            check(ref[0] == OK and ref[-6:] == ["4/0", "0", "4/0", "4/0", "4/0", "0"], case, ref)
        WRITTEN.write_bytes(b"intact")
        r = one("rust", "write", method, action, target)
        key = (codec, case, method, action)
        check(r[0] == OK and all(t == OK for t in r[1:-6]), key, r)
        if rejected:
            error = r[-6]
            check(error.startswith("2/") if action == "reject" else error == "6/1000", key, r)
            check(r[-6:] == [error, "0", error, error, error, "0"], key, r)
            check(WRITTEN.read_bytes() == b"intact" and not SINK.read_bytes(), key)
            result = 0, 0, "-"
        else:
            check(r[-6:] == [ERROR, "1", OK, ERROR, OK, "1"], key, r)
            new = WRITTEN.read_bytes()
            check(new and new == SINK.read_bytes(), key)
            result = verify(case, action, target, data, new, LIBS if ref[0] == OK else ["rust"])
        yield (*key, " ".join(ref).strip(), " ".join(r), *result)


if __name__ == "__main__":
    if COMPRESSED:
        from pathlib import Path
        LIBS.update(upstream=Path(os.environ["P235_X"]), rust=WORK / "exp")
    run("./write-rs", "prepare")
    save("deflate" if COMPRESSED else "write", "codec case input action upstream rust tracks samples decoded_planes",
         (r for c in CODECS for fixture in fixtures(c) for r in exercise(c, *fixture)))
