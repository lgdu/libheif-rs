#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check independent ICC associations with libheif, and RGB transforms with Little CMS."""
import argparse
from contextlib import ExitStack
import csv
import ctypes as ct
import ctypes.util
import io
import math
import os
from pathlib import Path
import struct
import subprocess
import tempfile

from p182_grid import client, invoke, require


def lcms(samples, profile, intent, forward):
    """Use double-precision RGB on both ends with optimization disabled."""
    name = ct.util.find_library("lcms2")
    require(name, "Little CMS 2 is required")
    lib = ct.CDLL(name)
    ptr, uint = ct.c_void_p, ct.c_uint32

    def api(symbol, result, *args):
        fn = getattr(lib, "cms" + symbol)
        fn.restype = result
        fn.argtypes = args
        return fn

    with ExitStack() as stack:
        def own(obj, release):
            require(obj, "Little CMS allocation failed before " + release)
            free = api(release, ct.c_int if release == "CloseProfile" else None, ptr)
            stack.callback(free, obj)
            return obj

        data = profile.read_bytes()
        device = own(api("OpenProfileFromMem", ptr, ptr, uint)(data, len(data)), "CloseProfile")
        white = (ct.c_double * 3)(0.3127, 0.3290, 1)
        rgb = (ct.c_double * 9)(0.708, 0.292, 1, 0.170, 0.797, 1, 0.131, 0.046, 1)
        unity = own(api("BuildGamma", ptr, ptr, ct.c_double)(None, 1), "FreeToneCurve")
        curves = (ptr * 3)(unity, unity, unity)
        linear = own(api("CreateRGBProfile", ptr, ptr, ptr, ptr)(white, rgb, curves), "CloseProfile")
        fmt = (1 << 22) | (4 << 16) | (3 << 3)  # TYPE_RGB_DBL
        source, target = (device, linear) if forward else (linear, device)
        build = api("CreateTransform", ptr, ptr, uint, ptr, uint, uint, uint)
        transform = own(build(source, fmt, target, fmt, intent, 0x100), "DeleteTransform")
        pixels = (ct.c_double * len(samples))(*(s / 65535 for s in samples))
        result = (ct.c_double * len(samples))()
        api("DoTransform", None, ptr, ptr, ptr, uint)(transform, pixels, result, len(samples) // 3)
        require(all(map(math.isfinite, result)), "nonfinite reference output")
        return result, api("GetEncodedCMMversion", uint)()


def codes(values):
    return [round(65535 * max(0., min(1., v))) for v in values]


# Matrix and sampled TRCs from icc-profiles-free. Never upload the profiles.
DISPLAYS = ("sRGB", "compatibleWithAdobeRGB1998", "LStar-RGB", "CineonLog_M",
            "CineonLog_M_Knee_10", "CineonLog_M_Knee_20", "CineonLog_M_Knee_30", "CineonLog_M_Knee_60")


def displays(work):
    samples = struct.unpack("<5184H", (work / "display.bin").read_bytes())
    for index, label in enumerate(DISPLAYS):
        for intent in range(3):
            expected, version = lcms(samples, work / f"display-{index}.icc", intent, False)
            actual = struct.unpack("<5184H", (work / f"display-{index}-{intent}.bin").read_bytes())
            errors = [abs(a - b) for a, b in zip(actual, codes(expected), strict=True)]
            yield (f"Little CMS {version}", label, "display", intent, len(errors)//3,
                   max(errors), "", "", "")


def probes(work):
    samples = struct.unpack("<384H", (work / "samples.bin").read_bytes())
    for label in ["xyz8", "xyz16", "lab8", "lab16"]:
        for intent in range(3):
            for direction in ["in", "out"]:
                forward = direction == "in"
                expected, version = lcms(samples, work / f"{label}.icc", intent, forward)
                data = (work / f"{label}-{intent}-{direction}.bin").read_bytes()
                actual = codes(struct.unpack("<384d", data)) if forward else struct.unpack("<384H", data)
                errors = [abs(a - b) for a, b in zip(actual, codes(expected), strict=True)]
                yield (f"Little CMS {version}", label, direction, intent, len(errors)//3,
                       max(errors), "", "", "")


def fnv(data):
    v = 14695981039346656037
    for byte in data:
        v = ((v ^ byte) * 1099511628211) & 0xffffffffffffffff
    return f"{v:016x}"


def compare(work, args):
    providers = [(args.prefix / "lib/libheif.so.1").resolve(strict=True), args.rust.resolve(strict=True)]
    require(not providers[0].samefile(providers[1]), "independent providers required")
    metadata = client(work / "metadata", "p20_presentation.c", args.prefix, providers)
    pixels = client(work / "pixels", "p162_gain.c", args.prefix, providers)
    for ext in ("heic", "avif"):
        hashes = set()
        for i, label in enumerate(["matrix", "xyz16"]):
            icc = (work / f"{ext}-{i}.icc").read_bytes()
            for j in [0, 1]:
                path = work / f"{ext}-{i}-{j}.{ext}"
                a, b = (invoke([metadata, path], lib) for lib in providers)
                require(a == b, f"{path} ICC mismatch")
                fields = a.decode().split()
                require(fields[2] == str(j) and fields[9:11] == [str(len(icc)), fnv(icc)], fields)
                a, b = (invoke([pixels, path], lib) for lib in providers)
                require(a == b, f"{path} raw pixels differ")
                row, = csv.DictReader(io.StringIO(a.decode()))
                hashes.add((row["base_fnv64"], row["gain_fnv64"]))
                require(len(hashes) == 1, f"{path} associated profiles changed decoded pixels")
                yield ("libheif 1.23.7", label, ext, "", "", "", "alternate" if j else "base",
                       row["base_fnv64"], row["gain_fnv64"])


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--prefix", type=Path, required=True, help="libheif 1.23.7 prefix")
    ap.add_argument("--rust", type=Path, required=True, help="libheif-rs shared library")
    ap.add_argument("--output", type=Path, required=True)
    ap.add_argument("--profiles", type=Path, default=Path("/usr/share/color/icc"),
                    help="directory from icc-profiles-free")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        for i, label in enumerate(DISPLAYS):
            (work / f"display-{i}.icc").write_bytes((args.profiles / f"{label}.icc").read_bytes())
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-avif", "-p", "heif-heic",
                        "--features", "encode", "--lib", "p214"], check=True,
                       env=dict(os.environ, HEIF_P214_ICC_OUTPUT=str(work)))
        rows = list(probes(work))
        rows.extend(displays(work))
        require(max(row[5] for row in rows) <= 4, f"RGB16 error exceeds tolerance: {rows}")
        rows.extend(compare(work, args))
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(["reference", "profile", "direction_or_format", "intent", "pixels",
                         "max_delta_rgb16", "preferred", "base_fnv64", "gain_fnv64"])
        writer.writerows(rows)


if __name__ == "__main__":
    main()
