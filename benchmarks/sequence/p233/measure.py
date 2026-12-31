#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Use libheif for container behaviour, and independent pixel and ICC references."""

import argparse
import csv
import ctypes as c
from hashlib import sha256
from io import BytesIO
from pathlib import Path
import sys
from PIL import Image, ImageCms

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "p223"))
# Reuse the P22 command wrappers without publishing any downloaded images.
from compare import check, reference, run  # noqa: E402


def write(folder, name, rows):
    rows = list(rows)
    with (folder / ("p233-" + name + ".csv")).open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


def get(root, row, fetch, suffix=".jpg"):
    root.mkdir(exist_ok=True, parents=True)
    path = root / (row["case"] + suffix)
    if not path.exists() and fetch:
        content = run(
            "curl",
            "-q",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "-fsSL",
            "--max-filesize",
            "13000000",
            "--max-time",
            "55",
            "--retry",
            "3",
            row["url"],
        ).stdout
        check(sha256(content).hexdigest() == row["sha256"], row["case"])
        path.write_bytes(content)
    content = path.read_bytes()
    check(sha256(content).hexdigest() == row["sha256"], row["case"])
    Path(path.name).write_bytes(content)
    return path


def oracle(sample, profile, intent):
    """Pin both destination profile versions, independent of Pillow's bundled library."""
    lib = c.CDLL("liblcms2.so.2")
    p, u = c.c_void_p, c.c_uint

    def call(fn, ret, *params):
        method = getattr(lib, "cms" + fn)
        method.restype = ret
        method.argtypes = [arg[0] for arg in params]
        return method(*(arg[1] for arg in params))

    version = call("GetEncodedCMMversion", u)
    src = call("OpenProfileFromMem", p, (p, profile), (u, len(profile)))
    dst = call("Create_sRGBProfile", p)
    check(src and dst)
    result = [version]
    try:
        for v in (2.1, 4.4):
            call("SetProfileVersion", None, (p, dst), (c.c_double, v))
            # TYPE_CMYK_8 -> TYPE_RGB_8. NOOPTIMIZE keeps both PCS stages.
            transform = call(
                "CreateTransform",
                p,
                (p, src),
                (u, 6 << 16 | 4 << 3 | 1),
                (p, dst),
                (u, 4 << 16 | 3 << 3 | 1),
                (u, intent),
                (u, 0x100),
            )
            check(transform)
            try:
                buffer = c.create_string_buffer(len(sample) // 4 * 3)
                call(
                    "DoTransform", None, (p, transform), (p, sample), (p, buffer), (u, len(sample) // 4)
                )
                result.append(buffer.raw)
            finally:
                call("DeleteTransform", None, (p, transform))
    finally:
        for handle in (src, dst):
            call("CloseProfile", u, (p, handle))
    return result


def inks(root, fetch):
    with (HERE / "ink.csv").open() as f:
        inputs = list(csv.DictReader(f))
    check(len(inputs) == len(set(r["sha256"] for r in inputs)) == 8)
    for row in inputs:
        name = row["case"]
        path = get(root, row, fetch)
        model, *summary = run("./make", "ink", name).stdout.decode().splitlines()
        with Image.open(path) as image:
            width, height = image.size
            profile = image.info["icc_profile"]
            check(
                image.mode == "CMYK"
                and model == ("CMYK" if image.info["adobe_transform"] == 0 else "YCCK")
            )
            check(Path("input.icc").read_bytes() == profile)
            ink = image.tobytes()
            check(ink == Path("inks.raw").read_bytes(), name, "device samples")
        reference_codes = []
        for plugin in ("jpeg", "ffmpeg"):
            ref = reference(name, "JPEG", plugin, "rgb")
            reference_codes.append(ref.stderr.decode().strip() if ref.returncode else "rgb")
        step = (width * height + 65535) // 65536
        sample = b"".join(ink[p : p + 4] for p in range(0, len(ink), step * 4))
        n = len(sample) // 4
        patch = Image.frombytes("CMYK", (n, 1), sample)
        src = ImageCms.ImageCmsProfile(BytesIO(profile))
        target = ImageCms.createProfile("sRGB")
        check(len(summary) == 4)
        pillow = str(ImageCms.core.littlecms_version)
        device = tuple(map(int, pillow.split(".")[:2])) >= (2, 18)
        for i, line in enumerate(summary):
            idx, outcome, *other = line.split()
            check(int(idx) == i)
            allowed = name != "TwelveMonkeys5" and (name != "TwelveMonkeys6" or i == 0)
            check(outcome == ("ok" if allowed else "reject"), name, i, outcome)
            r = dict(
                file=name,
                model=model,
                width=width,
                height=height,
                libheif_jpeg=reference_codes[0],
                libheif_ffmpeg=reference_codes[1],
                icc_bytes=len(profile),
                icc_sha256=sha256(profile).hexdigest(),
                inks_sha256=sha256(ink).hexdigest(),
                inks_equal=width * height * 4,
                intent=i,
                policy=outcome,
                rgb_samples="",
                negative="",
                above_one="",
                different="",
                max_delta="",
                mean_delta="",
                rgb_sha256="",
                pillow_lcms=pillow,
                system_lcms="",
                v2_max="",
                v4_max="",
                device_neutral_max="",
            )
            # Also check malformed RGB profile on CMYK input and incomplete intent sets.
            if outcome == "reject":
                r["policy"] = " ".join(other)
            else:
                # Little CMS NOOPTIMIZE compares the device tables themselves instead
                # of reducing this particular transform to a cached output cube.
                native = ImageCms.profileToProfile(
                    patch, src, target, renderingIntent=i, outputMode="RGB", flags=0x100
                ).tobytes()
                version, v2, v4 = oracle(sample, profile, i)
                legacy = Path(f"neutral-{i}.rgb").read_bytes()
                default = Path(f"out-{i}.rgb").read_bytes()
                raw = Path(f"raw-{i}.rgb").read_bytes()

                def maximum(a, b):
                    return max(abs(x - y) for x, y in zip(a, b, strict=True))

                actual = default if device else legacy
                r.update(
                    system_lcms=version,
                    v2_max=maximum(raw, v2),
                    v4_max=maximum(default if version >= 2180 else legacy, v4),
                    device_neutral_max=maximum(default, legacy),
                )
                check(len(actual) == len(native) == n * 3)
                diff = [abs(a - b) for a, b in zip(actual, native, strict=True)]
                r.update(
                    rgb_samples=n,
                    negative=other[0],
                    above_one=other[1],
                    different=sum(d != 0 for d in diff),
                    max_delta=max(diff),
                    mean_delta=f"{sum(diff) / len(diff):.6f}",
                    rgb_sha256=sha256(default).hexdigest(),
                )
                check(max(r["max_delta"], r["v2_max"], r["v4_max"]) <= 1, name, i, r)
            print(
                name,
                model,
                i,
                r["policy"],
                r["max_delta"],
                r["mean_delta"],
                *reference_codes,
                flush=True,
            )
            yield r


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("input", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--fetch", action="store_true")
    args = p.parse_args()
    write(args.out, "ink", inks(args.input, args.fetch))
