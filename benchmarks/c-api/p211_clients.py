#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay new mixed-brand and mixed-codec probes after native.sh clients."""
import argparse
import csv
import os
import shutil
import subprocess
import tempfile
from pathlib import Path
from struct import pack

from compare import read


def invoke(lib, *cmd):
    env = dict(os.environ, LD_LIBRARY_PATH=f"{lib.parent}:{os.getenv('LD_LIBRARY_PATH', '')}",
               LD_BIND_NOW="1")
    return subprocess.check_output(cmd, env=env, text=True)


def split_extents(data, n, idat):
    """Rebox our two pinned single-packet crops. Insert gaps between consecutive slices."""
    def atom(kind, content):
        return pack(">I4s", len(content) + 8, kind) + content

    pos = data.index(b"meta") - 4
    end = pos + int.from_bytes(data[pos:pos + 4], "big")
    iloc = data.index(b"iloc") - 4
    payload = data[end + 8:]
    if (data[end + 4:end + 8] != b"mdat" or data[iloc:iloc + 34] !=
            pack(">I4sIHHHHIHII", 34, b"iloc", 0, 0x4440, 1, 1, 0, end + 8, 1, 0, len(payload))):
        raise ValueError("unexpected source layout")
    body = bytearray()
    spans = bytearray()
    for j in range(n):
        packet = payload[j * len(payload) // n:(j + 1) * len(payload) // n]
        spans.extend(pack(">II", len(body), len(packet)))
        body.extend(packet + b"\xff")
    # Version 1 has an explicit construction_method and a 32-bit base.
    offset = 0 if idat else end + 8 + 2 + (n - 1) * 8
    location = pack(">IHHHHHIH", 1 << 24, 0x4440, 1, 1, int(idat), 0, offset, n)
    meta = data[pos + 8:iloc] + atom(b"iloc", location + spans) + data[iloc + 34:end]
    if idat:
        return data[:pos] + atom(b"meta", meta + atom(b"idat", body))
    return data[:pos] + atom(b"meta", meta) + atom(b"mdat", body)


def check_extents(libs, work, tmp, out):
    data = Path("target/libheif-bench/libheif-1.23.7/tests/data")
    client = work / "client"
    records = []
    for filename in ("clap_cropped_irot_imir.avif", "clap_cropped.heic"):
        path = data / filename
        reference = read(client, libs["upstream"], path, "borrow")
        if reference[0] != "ok":
            raise ValueError(reference)
        for idat in (False, True):
            for n in (1, 32, 33):
                probe = tmp / path.name
                probe.write_bytes(split_extents(path.read_bytes(), n, idat))
                pair = [read(client, lib, probe, "borrow") for lib in libs.values()]
                if pair[0] != pair[1] or (n <= 32 and pair[0] != reference) or (
                        n > 32 and pair[0][0] != "read"):
                    raise ValueError((filename, idat, n, pair))
                row = pair[0]
                records.append([filename, "idat" if idat else "mdat", n, *row[:3], row[-1]])
    with (out / "extents.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(["source", "storage", "count", "stage", "error", "suberror", "rgb_sha256"])
        writer.writerows(records)


def compare(prefix, work, tmp):
    libs = {"upstream": prefix / "lib/libheif.so.1", "rust": work / "rust/libheif.so.1"}
    if os.path.samefile(*libs.values()):
        raise ValueError("expected two distinct libraries")
    out = work / "p21"
    out.mkdir(exist_ok=True)

    check_extents(libs, work, tmp, out)
    paths = []
    names = []
    for first, second in [(b"avif", b"heic"), (b"heic", b"avif")]:
        ftyp = b"\0\0\0\x18ftypzzzz\0\0\0\0" + first + second
        for n in range(len(ftyp) + 1):
            path = tmp / f"{first.decode()}-{n}.bin"
            path.write_bytes(ftyp[:n])
            paths.append(path)
            names.append(first.decode() + "-first")
    results = [invoke(lib, work / "brands", lib, *paths) for lib in libs.values()]
    if results[0] != results[1]:
        raise ValueError("brand prefix mismatch")
    header, *rows = list(csv.reader(results[0].splitlines()))
    with (out / "prefixes.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(header)
        for name, row in zip(names, rows, strict=True):
            writer.writerow([name, *row[1:]])

    client = tmp / "collection"
    subprocess.run([os.environ.get("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-Werror",
                    "-O2", "-fPIC", f"-I{prefix}/include", "benchmarks/c-api/p211_collection.cc",
                    f"-L{prefix}/lib", "-lheif", "-ldl", "-o", client], check=True)
    script = work / "node-tests/collection.js"
    shutil.copyfile("bindings/node/collection.js", script)
    records = []
    for primary in (0, 1):
        brands = []
        for encoder, lib in libs.items():
            path = tmp / f"{primary}-{encoder}.heif"
            invoke(lib, client, lib, "write", path, str(primary))
            raw = path.read_bytes()
            size = int.from_bytes(raw[:4], "big")
            if not (16 <= size <= len(raw) and raw[4:8] == b"ftyp"):
                raise ValueError("missing ftyp")
            brands.append(raw[:size])
            readers = []
            for decoder, reader in libs.items():
                data = invoke(reader, client, reader, f"read-{decoder}", path, str(primary))
                items = sorted(csv.reader(data.splitlines()), key=lambda row: int(row[1]))
                if [row[:4] for row in items] != [[str(primary), str(i), str(w), "64"]
                                                   for i, w in enumerate([64, 96])]:
                    raise ValueError("wrong image list")
                hashes = [row[4] for row in items]
                if invoke(reader, "node", script, path, str(primary)).strip().split(",") != hashes:
                    raise ValueError("asynchronous JS and retained C++ handle output differ")
                readers.append(hashes)
                records.append([encoder, decoder, primary, raw[8:12].decode(), *hashes])
            if readers[0] != readers[1]:
                raise ValueError("mixed image collection pixel mismatch")
        if brands[0] != brands[1]:
            raise ValueError(f"brand difference {brands!r}")
    with (out / "collections.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(["writer", "reader", "primary_index", "brand", "hevc_rgba", "av1_rgba"])
        writer.writerows(records)
    print(f"{len(rows)} brand prefixes and {len(records)} mixed-codec C++/Node reads")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=Path("target/c-api"))
    parser.add_argument("--prefix", type=Path, default=Path("target/libheif-bench/install"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=args.work) as scratch:
        compare(args.prefix.resolve(), args.work.resolve(), Path(scratch))
