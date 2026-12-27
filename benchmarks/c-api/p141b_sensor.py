#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check opt-in capture table transfer against an unci-enabled libheif."""
import argparse
import csv
import os
from pathlib import Path
import platform
import subprocess
import tempfile


FORMATS = ("unci", "heic", "avif")
TAGS = (b"cmpd", b"splz", b"sbpm", b"snuc")


def tables(data, tags=TAGS, parents=(b"meta", b"iprp", b"ipco")):
    """Return bounded payload ranges from a generated fixture."""
    lo, hi = 0, len(data)
    for part in (*parents, None):
        while lo < hi:
            size = int.from_bytes(data[lo:lo + 4], "big")
            kind = data[lo + 4:lo + 8]
            if size < 8 or lo + size > hi:
                raise ValueError("invalid fixture box")
            if part == kind:
                hi = lo + size
                lo += 12 if kind == b"meta" else 8
                break
            if not part and kind in tags:
                yield kind, lo + 8, lo + size
            lo += size
        else:
            if part:
                raise ValueError(f"missing {part!r}")


def payloads(path, tags=TAGS):
    data = path.read_bytes()
    # Compare payloads even for HEIC and AVIF, where the original decoder
    # recognizes the associations but doesn't expose the typed table APIs.
    return sorted((kind, data[start:end]) for kind, start, end in tables(data, tags))


def image_data(path):
    data = path.read_bytes()
    packet, = (data[start:end] for _, start, end in tables(data, (b"mdat",), ()))
    return packet


def rgba_tables(expected):
    # Preserve the RGB scope of an empty list when the decoder adds alpha.
    result = []
    for tag, data in expected:
        if tag == b"cmpd":
            data = bytes.fromhex("00000004 0004 0005 0006 0007")
        elif tag == b"sbpm":
            data = data[:4] + bytes.fromhex("00000003 00000000 00000001 00000002") + data[8:]
        result.append((tag, data))
    return sorted(result)


def variant(path, mode):
    data = bytearray(path.read_bytes())
    for kind, start, end in tables(data):
        if kind == b"cmpd" and mode != "bad-index":
            # Swap R and G in the component definitions, or duplicate G.
            data[start + 4:start + 8] = bytes.fromhex("00050005" if mode == "duplicate" else "00050004")
        elif mode == "permuted":
            # Remap each table's zero-based indices with the same permutation.
            count = int.from_bytes(data[start + 4:start + 8], "big")
            for i in range(start + 8, start + 8 + 4 * count, 4):
                if i + 4 > end:
                    raise ValueError("short index table")
                index = int.from_bytes(data[i:i + 4], "big")
                data[i:i + 4] = {0: 1, 1: 0}.get(index, index).to_bytes(4, "big")
        elif mode == "bad-index" and kind == b"snuc":
            data[start + 8:start + 12] = (3).to_bytes(4, "big")
    out = path.with_name(mode + path.suffix)
    out.write_bytes(data)
    return out


def probe(args, tmp):
    if args.original.samefile(args.rust):
        raise ValueError("expected two distinct libheif builds")
    exe = tmp / "client"
    subprocess.run([os.getenv("CC", "cc"), "-std=c11", "-fPIC", "-Wall", "-Wextra", "-Werror",
                    "-O2", f"-I{args.prefix}/include", Path(__file__).with_suffix(".c"),
                    f"-L{args.prefix}/lib", "-lheif", "-ldl", "-o", exe], check=True)

    libs = {"original": args.original.absolute(), "rust": args.rust.absolute()}
    for name, lib in libs.items():
        (tmp / name).mkdir()
        for alias in ("libheif.so.1", "libheif.so"):
            (tmp / name / alias).symlink_to(lib)

    def invoke(name, op, fmt, *paths):
        lib = libs[name]
        env = dict(os.environ, LD_LIBRARY_PATH=f"{tmp / name}:{lib.parent}:{os.getenv('LD_LIBRARY_PATH', '')}")
        return subprocess.check_output([exe, lib, op, fmt, *paths], text=True, env=env, timeout=45).splitlines()

    ref = tmp / "original.unci"
    invoke("original", "baseline", "unci", ref)
    expected = payloads(ref)
    typed = invoke("original", "read", "unci", ref)[0].partition(",")[2]

    def verify(path, case, source, fmt):
        if payloads(path) != expected:
            raise ValueError(f"table bytes differ from unci baseline: {path.name}")
        for reader in libs:
            opaque = reader == "original" and fmt != "unci"
            lines = invoke(reader, "opaque" if opaque else "read", fmt, path)
            value = "pol=0 bad=0 nuc=0" if opaque else typed
            if lines != [f"sensor-{fmt},{value}"]:
                raise ValueError((case, path.name, reader, lines))
            yield case, source, fmt, reader, "exact", value

    def reject(op, path, fmt):
        lines = invoke("rust", op, fmt, path)
        if lines[-1] != f"reject-{fmt},4/0":
            raise ValueError((op, fmt, lines))
        return op, path.name, fmt, "rust", "", "rejected 4/0"

    for source in (ref, *(tmp / f"rust.{fmt}" for fmt in FORMATS)):
        fmt = source.suffix[1:]
        if source != ref:
            invoke("rust", "write", fmt, source)
        yield from verify(source, "direct", source.name, fmt)
        for dest in FORMATS:
            if fmt != dest:
                out = tmp / f"{source.name}.{dest}"
                invoke("rust", "copy", dest, source, out)
                yield from verify(out, "copy", source.name, dest)
        # Packed RGB shares a single plane across three component IDs.
        out = tmp / f"{source.name}.packed.avif"
        invoke("rust", "packed", "avif", source, out)
        yield from verify(out, "packed", source.name, "avif")
        for op in ("resize", "crop"):
            yield reject(op, source, fmt)
        if fmt != "unci":
            yield reject("mismatch", source, fmt)
            for mode in ("duplicate", "bad-index"):
                yield reject("malformed", variant(source, mode), fmt)
            permuted = variant(source, "permuted")
            out = tmp / f"{source.name}.permuted.unci"
            invoke("rust", "copy", "unci", permuted, out)
            yield from verify(out, "permuted", source.name, "unci")


    # Stage a GIMI update on an item with camera and sensor properties.
    # The annotation writer must copy the original packet byte-for-byte.
    camera = [(b"cmex", bytes.fromhex("00000001 00000001")),
              (b"cmin", bytes.fromhex("00000c00 00001000 00000800 00000800"))]
    gimi = bytes.fromhex("261ef3741d975bbaacbd9d2c8ea73522") + b"capture-test"
    for fmt, dest in zip(FORMATS, ("heic", "avif", "unci")):
        before, source = tmp / f"before.{fmt}", tmp / f"together.{fmt}"
        invoke("rust", "annotate", fmt, before, source)
        if (image_data(before) != image_data(source) or payloads(before) != expected
                or payloads(source, (b"uuid",)) != [(b"uuid", gimi)]):
            raise ValueError(f"GIMI edit changed an image or failed: {fmt}")
        for path in (before, source):
            if payloads(path, (b"cmin", b"cmex")) != camera:
                raise ValueError(f"camera changed: {path.name}")
        yield from verify(source, "annotate", before.name, fmt)

        out = tmp / f"rgba.{dest}"
        invoke("rust", "rgba-copy", dest, source, out)
        if payloads(out) != rgba_tables(expected) or payloads(out, (b"cmin", b"cmex")) != camera:
            raise ValueError(f"capture data changed across RGBA conversion: {dest}")
        for reader in libs:
            operation = "rgba-read" if reader == "rust" else "rgba-native" if dest == "unci" else "rgba-opaque"
            invoke(reader, operation, dest, out)
            scope = "opaque" if operation == "rgba-opaque" else "1+2+3"
            yield "rgba", source.name, dest, reader, "RGB scope", f"camera=ok bad-map={scope}"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("prefix", "original", "rust", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    opts = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        rows = list(probe(opts, Path(work)))
    with opts.output.open("w", newline="") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(["arch", "case", "source", "output", "reader", "payloads", "observation"])
        for row in rows:
            writer.writerow([platform.machine(), *row])
