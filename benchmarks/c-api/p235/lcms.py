# SPDX-License-Identifier: LGPL-3.0-or-later
"""Standalone Little CMS reference. Only the Linux runtime library is needed."""

import ctypes as ct
import numpy as np
from common import check

cms = ct.CDLL("liblcms2.so.2")
Ptr = ct.c_void_p
U32 = ct.c_uint32
Float = ct.c_double
RGB_16 = 4 << 16 | 3 << 3 | 2
RGB_FLT = 1 << 22 | 4 << 16 | 3 << 3 | 4


def use(name, ret, *args):
    fn = getattr(cms, "cms" + name)
    fn.argtypes = args
    fn.restype = ret
    return fn


build_gamma = use("BuildGamma", Ptr, Ptr, Float)
free_curve = use("FreeToneCurve", None, Ptr)
new_profile = use("CreateRGBProfile", Ptr, Ptr, Ptr, Ptr)
save_profile = use("SaveProfileToMem", ct.c_int, Ptr, Ptr, Ptr)
open_profile = use("OpenProfileFromMem", Ptr, Ptr, U32)
close = use("CloseProfile", ct.c_int, Ptr)
new_transform = use("CreateTransform", Ptr, Ptr, U32, Ptr, U32, U32, U32)
delete = use("DeleteTransform", None, Ptr)
apply = use("DoTransform", None, Ptr, Ptr, Ptr, U32)


def as_bytes(profile):
    n = U32()
    check(profile and save_profile(profile, None, ct.byref(n)))
    target = ct.create_string_buffer(n.value)
    check(save_profile(profile, target, ct.byref(n)))
    return target.raw[: n.value]


def profile(white, primaries, gamma):
    wp = (Float * 3)(*white, 1.0)
    p = (Float * 9)(*(v for pair in primaries for v in (*pair, 1.0)))
    curve = build_gamma(None, gamma)
    check(curve)
    try:
        profile = new_profile(wp, p, (Ptr * 3)(curve, curve, curve))
        check(profile)
        try:
            return as_bytes(profile)
        finally:
            close(profile)
    finally:
        free_curve(curve)


def transform(
    source, destination, data, intent=1, floating=False, *, src_fmt=None, dst_fmt=None, channels=3
):
    src = open_profile(source, len(source))
    output = open_profile(destination, len(destination)) if destination else None
    check(src and (output or not destination))
    fmt = RGB_FLT if floating else RGB_16
    try:
        # No interpolation shortcut or cached samples.
        op = new_transform(src, src_fmt or fmt, output, dst_fmt or fmt, intent, 0x0140)
        check(op)
        try:
            dtype = np.float32 if floating else np.uint16
            pixels = np.ascontiguousarray(data, dtype=dtype)
            results = np.empty((*pixels.shape[:-1], channels), dtype=dtype)
            apply(op, pixels.ctypes.data, results.ctypes.data, results.size // channels)
            return results
        finally:
            delete(op)
    finally:
        close(src)
        if output:
            close(output)


XYZ_FLT = 1 << 22 | 9 << 16 | 3 << 3 | 4


def xyz_profile():
    create = use("CreateXYZProfile", Ptr)
    p = create()
    check(p)
    try:
        return as_bytes(p)
    finally:
        close(p)
