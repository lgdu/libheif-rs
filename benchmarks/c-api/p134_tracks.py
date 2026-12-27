# SPDX-License-Identifier: LGPL-3.0-or-later
"""Differential C/C++ track probes. Only edit the small synthetic movies we generate."""
import csv
import difflib
import os
from pathlib import Path
import struct
import subprocess
import sys


def boxes(data):
    while data:
        n, kind = struct.unpack_from(">I4s", data)
        assert 8 <= n <= len(data)
        yield kind, data[8:n]
        data = data[n:]


def box(kind, data):
    return struct.pack(">I4s", len(data) + 8, kind) + data


def word(n):
    return struct.pack(">I", n)


def edit(version, repeat, entries):
    payload = word(version << 24 | repeat) + word(len(entries))
    for length, start, rate in entries:
        payload += struct.pack(">Qqi" if version else ">Iii", length, start, rate)
    return box(b"elst", payload)


def variants(source):
    # Preserve all absolute media offsets even if the source put moov first.
    prefix = bytearray()
    for kind, data in boxes(source):
        if kind == b"moov":
            movie = data
            prefix.extend(box(b"free", bytes(len(data))))
        else:
            prefix.extend(box(kind, data))
    unit = 65536
    programs = {
        "gap-trim-dwell": edit(0, 1, [(12, -1, unit), (70, 20, unit), (41, 70, 0)]),
        "reverse-rate": edit(1, 0, [(41, 123, -unit), (164, 0, unit // 2), (41, -1, unit)]),
        "all-gap": edit(1, 0, [(246, -1, unit)]),
        "dwell-repeat": edit(0, 1, [(123, 0, 0)]),
        "nonzero-repeat": edit(1, 1, [(40, 40, unit)]),
        "mixed-clocks": edit(1, 1, [(246, 0, unit)]),
        "partial-pass": edit(0, 1, [(123, 0, unit)]),
        "no-full-pass": edit(1, 1, [(123, 0, unit)]),
        "infinite-cap": edit(1, 1, [(123, 0, unit)]),
        "sparse-ids": None,
    }
    for name, program in programs.items():
        mask = {2: 70001, 3: 99, 4: 90000, 5: 16, 6: 7} if name == "sparse-ids" else {}

        def change(kind, data):
            if kind == b"edts" and program is not None:
                data = program
            if kind in (b"mvhd", b"tkhd"):
                assert data[0] == 0
                if kind == b"tkhd" and mask:
                    i = struct.unpack_from(">I", data, 12)[0]
                    data = data[:12] + word(mask[i]) + data[16:]
                if kind == b"mvhd" and mask:
                    data = data[:-4] + word(max(mask.values()) + 1)
                if name == "mixed-clocks":
                    if kind == b"mvhd":
                        data = data[:12] + word(2000) + data[16:]
                    offset = 16 if kind == b"mvhd" else 20
                    data = data[:offset] + word(492) + data[offset + 4:]
                lengths = {"partial-pass": 180, "no-full-pass": 81, "infinite-cap": 0xffffffff}
                if name in lengths:
                    offset = 16 if kind == b"mvhd" else 20
                    data = data[:offset] + word(lengths[name]) + data[offset + 4:]
            if kind == b"tref" and mask:
                data = b"".join(box(k, b"".join(word(mask[i]) for i, in struct.iter_unpack(">I", v)))
                                for k, v in boxes(data))
            if kind == b"trak":
                data = b"".join(change(k, v) for k, v in boxes(data))
            return box(kind, data)

        yield name, prefix + box(b"moov", b"".join(change(k, v) for k, v in boxes(movie)))


def run(client, library, *args):
    env = dict(os.environ)
    env["LD_LIBRARY_PATH"] = str(library.parent) + ":" + env.get("LD_LIBRARY_PATH", "")
    return subprocess.check_output([client, library, *args], env=env, text=True, timeout=30)


def match(a, b, label):
    if a != b:
        diff = "".join(difflib.unified_diff(a.splitlines(True), b.splitlines(True)))
        raise AssertionError(f"{label}\n{diff}")


def main(work, reference, rust):
    results = []
    for codec in ("heic", "avif"):
        for alpha in ("0", "1"):
            writes = []
            for writer, lib in (("libheif", reference), ("rust", rust)):
                path = work / f"{writer}-{alpha}.{codec}"
                writes.append(run(work / "c", lib, codec, path, alpha))
                source = path.read_bytes()
                brands = next(boxes(source))[1][8:]
                assert b"unif" in [brands[i:i+4] for i in range(0, len(brands), 4)]
                cases = [("base", source), ("toggle", source), *variants(source)]
                for name, data in cases:
                    test = work / f"{writer}-{alpha}-{name}.{codec}"
                    test.write_bytes(data)
                    client = "cxx" if name in ("base", "sparse-ids", "reverse-rate") else "c"
                    args = ("read", test, str({"toggle": 1, "infinite-cap": 2}.get(name, 0)))
                    a = run(work / client, reference, *args)
                    b = run(work / client, rust, *args)
                    match(a, b, str(test))
                    if name == "base":
                        listed = [s.split(".")[0] for s in a.splitlines()[0].split()[1:]]
                        assert listed == writes[-1].splitlines()[1].split()[1:]
                    if name == "sparse-ids":
                        assert "default 70001\n" in a
                    assert a.count("end=13") >= 4
                    results.append((codec, alpha, writer, client, name, a.count("frame "), "equal"))
            match(*writes, f"writer IDs: {codec} alpha={alpha}")
    with (work.parent / "p134-tracks.csv").open("w", newline="") as out:
        w = csv.writer(out, lineterminator="\n")
        w.writerow(("codec", "alpha", "writer", "client", "case", "frames", "result"))
        w.writerows(results)
    print(f"Track comparisons {len(results)} passed, {sum(r[5] for r in results)} frames")


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
