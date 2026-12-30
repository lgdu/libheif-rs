#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read the two display items and verify their actual ipma associations."""

import argparse
from hashlib import sha256
from itertools import product
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from p134_tracks import boxes
from p182_grid import client, invoke, require
from p219_report import write


def metadata(data):
    # The fixtures use a single v0 ipma with 7-bit indices.
    root = dict(boxes(data))
    iprp = dict(boxes(dict(boxes(root[b"meta"][4:]))[b"iprp"]))
    props = list(boxes(iprp[b"ipco"]))
    ipma = iprp[b"ipma"]
    require(ipma[:4] == bytes(4), "unexpected fixture layout")
    pos = 8
    items = {}
    for _ in range(int.from_bytes(ipma[4:8], "big")):
        item, n = struct.unpack_from(">HB", ipma, pos)
        pos += 3
        require(item not in items and pos + n <= len(ipma), "association bounds")
        selected = []
        for index in ipma[pos : pos + n]:
            require(1 <= index & 127 <= len(props), "property index")
            selected.append((index, *props[(index & 127) - 1]))
        items[item] = selected
        pos += n
    require(pos == len(ipma), "trailing association")
    return items, sha256(root[b"mdat"]).hexdigest()


def single(items, item, key):
    values = [value for _, tag, value in items[item] if tag == key]
    require(len(values) <= 1, "ambiguous property")
    return values[0] if values else None


def compare(path, exe, libs):
    a, b = (invoke([exe, "read", path], lib) for lib in libs)
    require(a == b, "ABI result changed")
    rows = [line.split() for line in a.decode().splitlines()]
    require(len(rows) == 2 and all(len(r) == 12 for r in rows), "incomplete double image")
    return rows


def collection(tmp, exe, libs):
    for codec, idx in product(("avif", "heic"), (0, 1)):
        path = tmp / ("pair." + codec)
        provider = ("libheif", "rust")[idx]
        old, prev = {}, None
        for edit in (0, 1):
            invoke([exe, "write", path, codec, str(edit)], libs[idx])
            data = path.read_bytes()
            props, payload = metadata(data)
            require(len(props) == 2 and set(props) == {1, 2}, "two images")
            if edit:
                require(
                    old[1] == props[1] and prev == payload,
                    "edit leaked into first item or compressed data",
                )
            old, prev = props, payload
            base = single(props, 1, b"colr")
            require(
                base == single(props, 2, b"colr") == b"nclx\0\x09\0\x0d\0\x01\x80"
                and data.count(base) == 1,
                "shared NCLX",
            )
            original = []
            for matrix in (1, 9):
                selected = data.replace(base, base[:8] + matrix.to_bytes(2, "big") + base[10:])
                path.write_bytes(selected)
                require(metadata(selected)[1] == payload, "coding changed")
                results = compare(path, exe, libs)
                for i, r in enumerate(results):
                    item = i + 1
                    active = edit and i
                    expected = [
                        f"9/13/{matrix}/1",
                        f"{1000 + i}/{400 + i}",
                        f"{15635 + i}/{16450 + i}/{10000000 + i}/{50 + i}",
                        "45001/15635/16450" if active else "0/0/0",
                        "2030001" if active else "0",
                    ]
                    require(
                        int(r[0]) == item
                        and r[1:6] == expected
                        and r[6:11] == ["1/13/6/1", *expected[1:]],
                        r,
                    )
                    require(
                        single(props, item, b"clli") == struct.pack(">HH", 1000 + i, 400 + i), "light"
                    )
                    require(
                        single(props, item, b"mdcv")
                        == struct.pack(
                            ">8H2I",
                            35400,
                            14600,
                            8500,
                            39850,
                            6550,
                            2300,
                            15635 + i,
                            16450 + i,
                            10000000 + i,
                            50 + i,
                        ),
                        "mastering",
                    )
                    require(
                        single(props, item, b"amve")
                        == (struct.pack(">IHH", 45001, 15635, 16450) if active else None)
                        and single(props, item, b"ndwt")
                        == (struct.pack(">II", 0, 2030001) if active else None),
                        "environment",
                    )
                    if matrix == 9:
                        require(r[-1] != original[i][-1], "RGB ignored NCLX matrix")
                    yield dict(
                        codec=codec,
                        writer=provider,
                        edit=edit,
                        item=item,
                        handle=r[1],
                        decoded=r[6],
                        clli=r[2],
                        mastering=r[3],
                        ambient=r[4],
                        white=r[5],
                        rgb_fnv64=r[-1],
                        mdat=payload,
                    )
                if matrix == 1:
                    original = results


def tone(folder, exe, libs):
    for codec in ("avif", "heic"):
        for variant in ("distinct", "missing"):
            path = folder / f"{variant}.{codec}"
            data = path.read_bytes()
            original, rust = (invoke([exe, path], lib) for lib in libs)
            require(original == rust, "different C property associations")
            row = original.decode().split()
            base, target = map(int, row[:2])
            present = int(variant == "distinct")
            require(
                list(map(int, row[2:10])) == [1, 1, 1, 1, 1, present, present, 0],
                "group or property counts",
            )
            require(
                list(map(int, row[11:]))
                == [1065, 311, 8500, 39850, 6550, 2300, 35400, 14600, 15635, 16450, 10000000, 50],
                "primary metadata",
            )
            props, payload = metadata(data)
            for i, item in enumerate([base, target]):
                level = struct.pack(">HH", 1065 + i, 311 + i)
                master = struct.pack(
                    ">8H2I",
                    8500,
                    39850,
                    6550,
                    2300,
                    35400,
                    14600,
                    15635 + i,
                    16450 + i,
                    10000000 + i,
                    50 + i,
                )
                require(
                    single(props, item, b"clli") == (level if present or not i else None)
                    and single(props, item, b"mdcv") == (master if present or not i else None),
                    "raw HDR values",
                )
            nclx = single(props, target, b"colr")
            require(nclx[:6] == b"nclx\0\x0c", "DCI-P3 and Display P3 must remain distinct")
            yield dict(
                codec=codec,
                variant=variant,
                primary=base,
                alternate=target,
                alternate_primaries=12,
                base_clli="1065/311",
                alternate_clli="1066/312" if present else "absent",
                base_mdcv_peak=10000000,
                alternate_mdcv_peak=10000001 if present else "absent",
                mdat=payload,
            )


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for key in ["prefix", "rust", "layers", "output"]:
        p.add_argument("--" + key, required=True, type=lambda f: Path(f).resolve())
    args = p.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    libs = [(args.prefix / "lib/libheif.so.1").resolve(strict=True), args.rust.resolve(strict=True)]
    require(not libs[0].samefile(libs[1]), "same ABI provider")
    with TemporaryDirectory(dir=args.output) as work:
        tmp = Path(work)
        exe = client(tmp / "display", "p219_colour.c", args.prefix, libs)
        pair = client(tmp / "tmap", "p20_presentation.c", args.prefix, libs)
        rows = list(collection(tmp, exe, libs))
        targets = list(tone(args.layers, pair, libs))
        require(len(rows) == 32 and len(targets) == 4, "incomplete display metadata")
        write(args.output, "colour", rows)
        write(args.output, "renditions", targets)
        print(len(rows), "display metadata records,", len(targets), "tmap comparisons")


if __name__ == "__main__":
    main()
