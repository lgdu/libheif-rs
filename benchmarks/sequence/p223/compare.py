#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Real four-component JPEGs, indexed alpha and field order. Save summaries only."""

import argparse
import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
from PIL import Image


def check(ok, *values):
    if not ok:
        raise ValueError(values)


def run(*args, env_key=None, source=None, allow_error=False):
    env = os.environ.copy()
    if env_key:
        lib = Path(env[env_key + "_WORK"]) / "oracle/libheif"
        env["LD_LIBRARY_PATH"] = str(lib) + ":" + env.get("LD_LIBRARY_PATH", "")
    p = subprocess.run(args, env=env, input=source, capture_output=True, timeout=100)
    check(not p.returncode or (p.returncode == 1 and allow_error), args, p.returncode, p.stderr[-420:])
    return p


def reference(name, oracle, plugin, fmt):
    return run("./read", name + ".heif", plugin, fmt, env_key=oracle, allow_error=True)


def elementary(path):
    frames = json.loads(
        run(
            "ffprobe",
            "-v",
            "error",
            "-show_entries",
            "frame=width,height,pix_fmt,interlaced_frame,top_field_first",
            "-of",
            "json",
            path,
        ).stdout
    )["frames"]
    raw = run(
        "ffmpeg", "-v", "error", "-threads", "1", "-i", path, "-pix_fmt", "+", "-f", "rawvideo", "-"
    ).stdout
    return frames, raw


def result(name, decoder, ref, other, actual, expected):
    check(len(actual) == len(expected) > 0, name, len(actual), len(expected))
    errors = [abs(a - b) for a, b in zip(actual, expected, strict=True)]
    return [
        name,
        decoder,
        ref,
        other,
        len(actual),
        sum(v != 0 for v in errors),
        max(errors),
        f"{sum(errors) / len(errors):.6f}",
        sha256(actual).hexdigest(),
    ]


def orders():
    source = bytes(
        (17 * x + 41 * (y % 2) + 13 * y + 53 * c) % 256
        for c in range(3)
        for y in range(64)
        for x in range(96)
    )
    for name, fields, expected in [
        ("progressive", (0, 0), "Progressive"),
        ("tff", (1, 1), "TopFirst"),
        ("bff", (1, 0), "BottomFirst"),
        ("fake-interlaced", (0, 0), "Progressive"),
    ]:
        args = [] if name == "progressive" else [f"x264:{name}", "1"]
        run("./x264", name + ".heif", *args, env_key="AVC", source=source)
        run("./x264", name + ".avcs", "@sequence", "1", *args, env_key="AVC", source=source)
        order = run("./make", "orders", name).stdout.decode().strip()
        check(order == expected, name, order, expected)
        for suffix, n in [("", 1), ("-track", 3)]:
            stem = name + suffix
            frames, raw = elementary(stem + ".h264")
            check(len(frames) == n and len(raw) == n * 9216, stem, frames, len(raw))
            for f in frames:
                check((f["width"], f["height"]) == (96, 64), stem, f)
                check((f["interlaced_frame"], f["top_field_first"]) == fields, stem, f)
            out = Path(stem + ".ffmpeg").read_bytes()
            check(out == raw, stem)
            if not suffix:
                ref = reference(name, "AVC", "ffmpeg", "raw")
                check(ref.returncode == 0 and ref.stdout == raw, name, ref.stderr)
            yield result(stem, "ffmpeg", "libheif-write" if suffix else "libheif-both", order, out, raw)


def opacity():
    indices = [(i // 65 + i * 2) % 3 for i in range(65 * 47)]
    for name, alpha, width in [("straight", [0, 2033, 4095], 2), ("premultiplied", [0, 127, 255], 1)]:
        run("./make", "opacity", name)
        table = [[0, 99, 7], [0, 23, 211], [0, 13, 252]]
        rgb = bytes(c[i] for c in table for i in indices)
        expected = rgb + b"".join(alpha[i].to_bytes(width, "little") for i in indices)
        for plugin in ["openjpeg", "ffmpeg"]:
            raw = Path(name + "." + plugin).read_bytes()
            check(raw == expected, name, plugin)
            ref = reference(name, "J2K", plugin, "raw")
            check(
                ref.returncode == 0 and ref.stdout == bytes(indices),
                name,
                plugin,
                len(ref.stdout),
                ref.stderr,
            )
            yield result(name, plugin, "gray-indices", "manual-RGBA", raw, expected)


def filters():
    # In the Mozilla subsampled test, C is full size. M, Y and K have
    # one sample per 2x2. Use replicated samples to compare co-sited
    # interpolation and the default centred reconstruction on the same IDCT.
    name = "jpg-cmyk-2"
    plain = run("./ink", name + ".jpg", "0").stdout
    centered = run("./ink", name + ".jpg", "1").stdout
    with Image.open(name + ".jpg") as image:
        w, h = image.size
        check([(a, b) for _, a, b, _ in image.layer] == [(2, 2), (1, 1), (1, 1), (1, 1)])
    check(len(plain) == len(centered) == 4 * w * h)

    def row(x, y, c):
        p = 4 * (w * y + x) + c
        return (plain[p] + plain[p + 4]) // 2 if x % 2 and x + 1 < w else plain[p]

    def channel(x, y, c):
        a = row(x, y, c)
        return (a + row(x, y + 1, c)) // 2 if y % 2 and y + 1 < h else a

    cosited = bytearray()
    direct = bytearray()
    for y in range(h):
        for x in range(w):
            p = 4 * (w * y + x)
            k = channel(x, y, 3)
            for c in range(3):
                v = channel(x, y, c) if c else plain[p]
                cosited.append((v * k * 257) >> 16)
                direct.append((centered[p + c] * centered[p + 3] + 127) // 255)
    for backend, model, expected in [("jpeg", "centred", direct), ("ffmpeg", "co-sited", cosited)]:
        actual = Path(name + "." + backend).read_bytes()
        summary = result(name, backend, "component-filter", model, actual, expected)
        check(summary[6] <= (2 if backend == "ffmpeg" else 0), summary)
        yield summary


def ink(folder, fetch):
    folder.mkdir(exist_ok=True, parents=True)
    with Path(__file__).with_name("jpeg.csv").open() as handle:
        inputs = list(csv.DictReader(handle))
    check(len(inputs) == 5 and len(set(row["case"] for row in inputs)) == 5)
    for row in inputs:
        name = row["case"]
        fname = name + ".jpg"
        src = folder / fname
        if not src.exists() and fetch:
            content = run(
                "curl",
                "-q",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "-fsSL",
                "--max-filesize",
                "4000000",
                "--retry",
                "3",
                "--max-time",
                "20",
                row["url"],
            ).stdout
            check(sha256(content).hexdigest() == row["sha256"], name)
            src.write_bytes(content)
        data = src.read_bytes()
        check(sha256(data).hexdigest() == row["sha256"], name)
        Path(fname).write_bytes(data)
        model = run("./make", "ink", name).stdout.decode().strip()
        check(model == row["model"], name, model)
        with Image.open(fname) as image:
            check(image.mode == "CMYK", name)
            expected = image.convert("RGB").tobytes()
        frames, planes = elementary(fname)
        count = len(expected) // 3
        fmt = "gbrap" if model == "CMYK" else "yuva444p"
        check(len(frames) == 1 and frames[0]["pix_fmt"] == fmt, name, frames)
        check(planes[3 * count :] == bytes([255]) * count, name, fmt)
        check(planes[: 3 * count] == Path(name + ".planes").read_bytes(), name, fmt)
        for plugin in ["jpeg", "ffmpeg"]:
            ref = reference(name, "JPEG", plugin, "rgb")
            status = "2/0" if model == "CMYK" else "7/0" if plugin == "jpeg" else "4/3003"
            check(
                ref.returncode == 1
                and ref.stderr.strip().endswith(f"decode {status}".encode())
                and not ref.stdout,
                name,
                ref.stderr,
            )
            raw = Path(name + "." + plugin).read_bytes()
            check(plugin != "jpeg" or raw == expected, name, plugin)
            if plugin == "ffmpeg":
                # FFmpeg applies K before exposing full-range component
                # planes. Check the render independently of Pillow rounding.
                a, b, c = [planes[j * count : (j + 1) * count] for j in range(3)]
                if model == "CMYK":
                    manual = bytes(x for pixel in zip(c, a, b, strict=True) for x in pixel)
                else:
                    manual = bytes(
                        max(0, min(255, round(x)))
                        for y, u, v in zip(a, b, c, strict=True)
                        for x in (
                            y + 1.402 * (v - 128),
                            y - 0.344136 * (u - 128) - 0.714136 * (v - 128),
                            y + 1.772 * (u - 128),
                        )
                    )
                delta = max(abs(x - y) for x, y in zip(raw, manual, strict=True))
                check(delta <= int(model == "YCCK"), name, delta)
            yield result(name, plugin, "decode-" + status, model + "-Pillow", raw, expected)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("cache", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--fetch", action="store_true")
    a = p.parse_args()
    rows = [*ink(a.cache, a.fetch), *filters(), *orders(), *opacity()]
    with a.out.open("w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow("case backend upstream comparison bytes changed maximum mae sha256".split())
        w.writerows(rows)
    print(len(rows), "independent codec comparisons")


if __name__ == "__main__":
    main()
