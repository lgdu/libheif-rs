#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read calibrated images on libheif 1.23.7 and Rust, then transcode on Rust."""
import argparse
import csv
from hashlib import sha256
import math
import os
from pathlib import Path
import platform
import subprocess
from tempfile import TemporaryDirectory

from author import run
from compare import require
from metadata_cases import boxes

FORMATS = {"heic": b"hvc1", "avif": b"av01", "unci": b"unci"}
CASES = ("signed", "singular", "q31", "isotropic", "uuid", "transformed")
UUIDS = (bytes.fromhex("22cc04c7d6d94e079d904eb6ecbaf3a3"), bytes.fromhex("4363e9145b7d4aab97aebea69803b434"))


def calibration(path, fmt, case):
    # These fixtures each contain just one primary image. Also compare fields
    # the 1.23.7 getters do not expose, such as omitted vs zero positions.
    meta = dict(boxes(dict(boxes(path.read_bytes()))[b"meta"][4:]))
    [(kind, infe)] = boxes(meta[b"iinf"][6:])
    require(kind == b"infe" and infe[0] == 2 and infe[8:12] == FORMATS[fmt], f"{path}: unexpected codec")
    props = dict(boxes(meta[b"iprp"]))
    wire = [(k, v) for k, v in boxes(props[b"ipco"])
            if k in (b"cmin", b"cmex") or (k == b"uuid" and v[:16] in UUIDS)]
    if case is None:
        require(not wire, f"{path}: camera data copied without opt-in")
    elif case == "uuid":
        require([(k, v[:16]) for k, v in wire] == [(b"uuid", uid) for uid in UUIDS], f"{path}: UUID mismatch")
    else:
        require([k for k, _ in wire] == [b"cmin", b"cmex"], f"{path}: missing or duplicate camera properties")
    return tuple(wire)


def compare(a, b, path):
    require(len(a) == len(b) == 14 and all(math.isclose(x, y, rel_tol=1e-13, abs_tol=1e-14)
                                           for x, y in zip(a, b)), f"{path}: {a} != {b}")


def exercise(work, args):
    client = work / "camera"
    source = Path(__file__).with_suffix(".c")
    subprocess.run([os.environ.get("CC", "cc"), "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror",
                    f"-I{args.prefix}/include", source, f"-L{args.prefix}/lib", "-lheif", "-ldl", "-o", client],
                   check=True)
    require(not args.original.samefile(args.rust), "expected two distinct libraries")
    libs = {}
    for name, library in (("upstream", args.original), ("rust", args.rust)):
        # Stage the SONAME even for builds that only emitted libheif.so.
        link = work / name / "libheif.so.1"
        link.parent.mkdir()
        link.symlink_to(library.resolve(strict=True))
        libs[name] = link

    def read(path):
        matrices = [tuple(map(float, run(client, lib, "read", path).split())) for lib in libs.values()]
        compare(*matrices, path)
        return matrices[0]

    def guards(fmt, case, src, raw):
        dest = {"heic": "avif", "avif": "unci", "unci": "heic"}[fmt]
        default = work / f"default.{dest}"
        if case == "signed":
            run(client, libs["rust"], "guard", dest, src, default)
            calibration(default, dest, None)
            # Unknown cmin version: pixels remain decodable. An explicit
            # request to carry the unknown calibration must fail atomically.
            data = src.read_bytes()
            marker = b"cmin" + raw[0][1]
            require(data.count(marker) == 1, "expected unique camera fixture")
            bad = work / f"malformed.{fmt}"
            bad.write_bytes(data.replace(marker, b"cmin\x01" + marker[5:]))
            run(client, libs["rust"], "malformed", dest, bad, default)
        elif case == "transformed":
            run(client, libs["rust"], "display", dest, src, default)

    # Additional assertions do not change the historical camera CSV.
    for writer, library in libs.items():
        for variant, op in (("6", "bake"), ("7", "quarter")):
            source = work / f"{writer}-{op}.unci"
            run(client, library, "write", "unci", variant, source)
            for reader in libs.values():
                run(client, reader, "pixels" if variant == "6" else "turned", source)
            for fmt in FORMATS:
                target = work / f"{writer}-{op}-out.{fmt}"
                run(client, libs["rust"], op, fmt, source, target)
                if op == "quarter":
                    require(not target.exists(), "unrepresentable matrix must fail atomically")
                else:
                    # The 1.23.7 getter uses nominal clap dimensions for the origin.
                    # With 32 rows of x265 padding it adds 16 to cy. Check the
                    # physical projection after re-decoding that same aperture.
                    cy = 32. if fmt == "heic" else 16.
                    require(read(target)[:5] == (-128., 128., 31., cy, 0.), "wrong camera getter")
                    if fmt == "heic":
                        restored = work / f"{writer}-padding.unci"
                        run(client, libs["rust"], "unpad", "unci", target, restored)
                        require(read(restored)[:5] == (-128., 128., 31., 16., 0.), "wrong physical camera")
                    run(client, libs["rust"], "baked", target)
                    if fmt == "unci":
                        run(client, libs["upstream"], "baked", target)
    controls = {}
    for writer, library in libs.items():
        for fmt in FORMATS:
            for i, case in enumerate(CASES):
                src = work / f"{writer}-{case}.{fmt}"
                run(client, library, "write", fmt, str(i), src)
                raw = calibration(src, fmt, case)
                matrix = read(src)
                expected, original = controls.setdefault(case, (raw, matrix))
                require(raw == expected, f"{src}: camera representation changed")
                compare(matrix, original, src)
                if writer == "upstream":
                    guards(fmt, case, src, raw)
                digest = sha256(b"".join(k + v for k, v in raw)).hexdigest()
                yield writer, fmt, case, "write", fmt, digest, *matrix
                # Case 5 is the same coded raster as case 1 with additional
                # presentation transforms. Transcode the original raster.
                target = controls["singular"][1] if case == "transformed" else original
                for dest in FORMATS:
                    if dest == fmt:
                        continue
                    out = work / f"{src.name}.{dest}"
                    run(client, libs["rust"], "convert", dest, src, out)
                    require(calibration(out, dest, case) == raw, f"{out}: lost camera data on conversion")
                    observed = read(out)
                    compare(observed, target, out)
                    yield writer, fmt, case, "convert", dest, digest, *observed
    compare(controls["uuid"][1], controls["signed"][1], "equivalent UUID calibration")
    require(controls["transformed"][1] != controls["singular"][1], "unexercised aperture/orientation")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("prefix", "original", "rust", "output"):
        parser.add_argument("--" + flag, type=Path, required=True)
    args = parser.parse_args()
    with TemporaryDirectory() as temp:
        rows = list(exercise(Path(temp), args))
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="") as f:
        csv_rows = csv.writer(f, lineterminator="\n")
        csv_rows.writerow("arch writer source case operation target camera_sha256 fx fy cx cy skew".split()
                          + [f"r{i}{j}" for i in range(3) for j in range(3)])
        csv_rows.writerows((platform.machine(), *row) for row in rows)
    print(f"Camera: {len(rows)} files verified by both libraries, {sum(r[3] == 'convert' for r in rows)} conversions")


if __name__ == "__main__":
    main()
