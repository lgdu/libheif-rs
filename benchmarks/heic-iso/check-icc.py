# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check the rendered primary grid against Little CMS, without saving pixels."""
import argparse
from contextlib import ExitStack
import csv
import ctypes as ct
from ctypes.util import find_library
import struct
import subprocess
import sys

import numpy as np


def convert(profile, samples):
    """Double precision RGB to linear BT.2020. Perceptual intent selects A2B0."""
    name = find_library("lcms2")
    if not name:
        raise RuntimeError("Little CMS 2 is required")
    lib = ct.CDLL(name)
    ptr, uint = ct.c_void_p, ct.c_uint32

    def api(name, result, *args):
        fn = getattr(lib, "cms" + name)
        fn.restype = result
        fn.argtypes = args
        return fn

    with ExitStack() as cleanup:
        def own(obj, release):
            if not obj:
                raise ValueError("Little CMS could not create a " + release)
            cleanup.callback(api(release, ct.c_int if release == "CloseProfile" else None, ptr), obj)
            return obj

        source = own(api("OpenProfileFromMem", ptr, ptr, uint)(profile, len(profile)), "CloseProfile")
        white = (ct.c_double * 3)(0.3127, 0.3290, 1)
        rgb = (ct.c_double * 9)(0.708, 0.292, 1, 0.170, 0.797, 1, 0.131, 0.046, 1)
        linear = own(api("BuildGamma", ptr, ptr, ct.c_double)(None, 1), "FreeToneCurve")
        curves = (ptr * 3)(linear, linear, linear)
        target = own(api("CreateRGBProfile", ptr, ptr, ptr, ptr)(white, rgb, curves), "CloseProfile")
        fmt = (1 << 22) | (4 << 16) | (3 << 3)  # TYPE_RGB_DBL
        build = api("CreateTransform", ptr, ptr, uint, ptr, uint, uint, uint)
        xform = own(build(source, fmt, target, fmt, 0, 0x100), "DeleteTransform")  # NOOPTIMIZE
        data = np.ascontiguousarray(samples, dtype=np.float64)
        out = np.empty_like(data)
        api("DoTransform", None, ptr, ptr, ptr, uint)(xform, data.ctypes.data,
                                                     out.ctypes.data, len(data))
        if not np.isfinite(out).all():
            raise ValueError("non-finite transform result")
        return np.clip(out, 0, 1), api("GetEncodedCMMversion", uint)()


def check(buffer):
    size, depth, count = struct.unpack_from("<III", buffer)
    if depth not in (8, 10) or not 0 < count <= 65536:
        raise ValueError("invalid probe header")
    profile = buffer[12:12+size]
    samples = np.frombuffer(buffer, [("rgb", "u1" if depth == 8 else "<u2", 3),
                                     ("rendered", "<u2", 3)], offset=12+size)
    if len(samples) != count or samples["rgb"].max() >= 1 << depth:
        raise ValueError("invalid RGB samples")
    target, version = convert(profile, samples["rgb"] / ((1 << depth) - 1))
    err = np.abs(samples["rendered"] - np.floor(target * 65535 + 0.5))
    return size, depth, count, version, round(err.mean(), 6), int(err.max())


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--worker", default="target/release/examples/icc-probes")
    p.add_argument("images", nargs="+")
    args = p.parse_args()
    rows = csv.writer(sys.stdout, lineterminator="\n")
    rows.writerow(["index", "icc_bytes", "depth", "samples", "lcms_version",
                   "mean_abs_rgb16", "max_abs_rgb16"])
    failed = 0
    for i, path in enumerate(args.images, 1):
        result = subprocess.run([args.worker, "--binary", path], stdout=subprocess.PIPE)
        if result.returncode:
            print(f"input {i} could not be rendered", file=sys.stderr)
            failed += 1
            continue
        rows.writerow([i, *check(result.stdout)])
    return int(failed != 0)


if __name__ == "__main__":
    sys.exit(main())
