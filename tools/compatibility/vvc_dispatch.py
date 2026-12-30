#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay the same synthetic VVC NAL units, bypassing the libheif plugin too."""

import csv
from hashlib import sha256
import os
from pathlib import Path
import platform
import re
import struct
import subprocess
import tempfile

PREVIEW = "87e001ab2f0620798143982fb32032834e5c8cd4"
SHAPE = struct.pack("<5I", 128, 128, 1, 8, 0)
SIZE = 128 * 128 * 3 // 2
PLANES = (("Y", 128), ("Cb", 64), ("Cr", 64))


def require(ok, message):
    if not ok:
        raise ValueError(message)


def run(cmd, env=None):
    proc = subprocess.run(cmd, env=env, capture_output=True, timeout=45)
    if proc.returncode:
        raise RuntimeError(f"{cmd} exited {proc.returncode}: {proc.stderr[-500:]} {proc.stdout[-500:]}")
    return proc.stdout


def linked(exe, env, name):
    libs = run(["ldd", exe], env).decode()
    hits = re.findall(r"^\s*" + re.escape(name) + r" => (.+?) \(0x", libs, re.M)
    require(len(hits) == 1 and "not found" not in libs, f"{exe} missing {name}")
    return Path(hits[0]).resolve(strict=True)


def modes():
    yield "default", -1
    yield "scalar", 0
    if platform.machine() == "aarch64":
        features = set(
            next(
                line.split(":")[1]
                for line in Path("/proc/cpuinfo").read_text().splitlines()
                if line.startswith("Features")
            ).split()
        )
        for n, (flag, label) in enumerate(
            [("asimd", "neon"), ("asimdrdm", "rdm"), ("sve", "sve"), ("sve2", "sve2")], 1
        ):
            if flag in features:
                yield label, n


def plugin(exe, name, source, out, env):
    run([exe, "decode", "still", name, source, out], env)
    data = out.read_bytes()
    out.unlink()
    require(len(data) == 20 + SIZE and data[:20] == SHAPE, "unexpected libheif raster")
    return data[20:]


def planes(data, reference):
    require(len(data) == len(reference) == SIZE, "expected one 8-bit I420 picture")
    offset = 0
    for plane, side in PLANES:
        end = offset + side * side
        actual = data[offset:end]
        target = reference[offset:end]
        errors = [abs(a - b) for a, b in zip(actual, target, strict=True)]
        different = [i for i, x in enumerate(errors) if x]
        first = ("", "") if not different else (different[0] % side, different[0] // side)
        yield [
            plane,
            len(actual),
            len(different),
            *first,
            max(errors),
            sha256(actual).hexdigest(),
            sha256(target).hexdigest(),
        ]
        offset = end
    require(offset == len(data), "trailing bytes")


def compare(out, aliasing=False):
    base = Path(os.environ["VVC_VECTOR_DIR"])
    ref = Path(os.environ["VVC_REFERENCE"])
    scalar = Path(os.environ["VVC_SCALAR_REFERENCE"])
    stable = Path(run(["pkg-config", "--variable=libdir", "libvvdec"]).decode().strip()).parent
    head = Path(os.environ["VVC_PREVIEW"]) / "deps"
    require((head / "revision").read_text().strip() == PREVIEW, "wrong preview revision")
    # libvvdec.so.3 is ABI stable. Use the same app and the same two copies
    # of libheif throughout. Verify both headers and actual loader choices.
    for name in ("vvdec.h", "vvdecDecl.h", "sei.h"):
        left, right = [(p / "include/vvdec" / name).read_bytes() for p in (stable, head)]
        require(left == right, f"review new public header {name}")
    app = head / "bin/vvdecapp"
    vectors = sorted(base.glob("*.266"))
    require(len(vectors) == 9, "expected all nine decodable cases")
    for deps, version in [(stable, "3.3.0"), (head, "3.4.0-dev")]:
        if aliasing:
            checked = head / "aliasing" / version
            require(
                not (checked / "lib/libvvdec.so.3").samefile(deps / "lib/libvvdec.so.3"),
                "expected separate rebuild",
            )
            deps = checked
        env = os.environ.copy()
        env.pop("LD_PRELOAD", None)
        env["LD_LIBRARY_PATH"] = str(deps / "lib") + ":" + env["LD_LIBRARY_PATH"]
        for exe in [ref, scalar, app]:
            require(
                linked(exe, env, "libvvdec.so.3").samefile(deps / "lib/libvvdec.so.3"), "wrong VVdeC"
            )
        require(
            not linked(ref, env, "libheif.so.1").samefile(linked(scalar, env, "libheif.so.1")),
            "missing scalar control",
        )
        require(
            run([app, "--version"], env).decode().strip().endswith("version " + version),
            "unexpected VVdeC build",
        )
        for vector in vectors:
            still = vector.with_suffix(".heif")
            encoder, quality = vector.stem.split("-")
            expected = vector.with_suffix(".yuv").read_bytes()
            require(
                plugin(ref, "ffmpeg", still, out, env) == expected, "independent FFmpeg output changed"
            )
            for mode, flag in modes():
                log = run([app, "--simd", str(flag), "-t", "1", "-b", vector, "-o", out], env)
                detected = re.findall(rb"SIMD=([^;\]]+)", log)
                require(len(detected) == 1, f"missing dispatch: {log[:150]}")
                actual = out.read_bytes()
                out.unlink()
                if mode in ("default", "scalar"):
                    wrapper = plugin(ref if mode == "default" else scalar, "vvdec", still, out, env)
                    require(
                        wrapper == actual, f"container or dispatch difference: {version} {mode} {vector}"
                    )
                if mode == "scalar" or platform.machine() == "x86_64":
                    require(actual == expected, f"independent mismatch: {version} {mode} {vector}")
                for row in planes(actual, expected):
                    yield [
                        version,
                        mode,
                        encoder,
                        quality,
                        sha256(vector.read_bytes()).hexdigest(),
                        *row,
                        detected[0].decode(),
                    ]


def main(aliasing=False):
    root = Path(os.environ["VVC_VECTOR_DIR"]).parent
    file = "vvc-aliasing.csv" if aliasing else "vvc-dispatch.csv"
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        rows = list(compare(Path(tmp) / "decoded.yuv", aliasing))
    with (root / file).open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(
            "version dispatch encoder quality packet_sha256 plane bytes different first_x first_y max_delta direct_sha256 ffmpeg_sha256 effective".split()
        )
        writer.writerows(rows)
    for version, mode in sorted(set((r[0], r[1]) for r in rows)):
        group = [r for r in rows if r[:2] == [version, mode]]
        print(
            version,
            mode,
            len(group),
            "planes",
            sum(bool(r[7]) for r in group),
            "different",
            max(r[10] for r in group),
            "maximum",
        )

    if aliasing:
        require(all(r[7] == 0 for r in rows), "check residuals with -fno-strict-aliasing")
        with (root / "vvc-dispatch.csv").open() as f:
            clean = list(csv.reader(f))[1:]
        for current, reference in zip(rows, clean, strict=True):
            require(
                current[:6] == reference[:6] and current[-2:] == reference[-2:],
                "dispatch, input or reference changed",
            )


if __name__ == "__main__":
    main()
    if platform.machine() == "aarch64":
        main(aliasing=True)
