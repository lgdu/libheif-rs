#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Additional local cross-reader comparisons. Only the CSV leaves this directory."""

import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
from PIL import Image


def run(*args, ref=None, source=None, check=True):
    env = os.environ.copy()
    if ref:
        lib = Path(env[ref + "_WORK"]) / "oracle/libheif"
        env["LD_LIBRARY_PATH"] = str(lib) + ":" + env.get("LD_LIBRARY_PATH", "")
    r = subprocess.run(args, env=env, input=source, capture_output=True, timeout=60)
    if r.returncode and check:
        raise ValueError(args, r.returncode, r.stderr[-300:])
    return r


def inputs():
    jpeg = Image.new("CMYK", (64, 16))
    for i, c in enumerate([(0, 0, 0, 0), (255, 0, 0, 0), (0, 128, 0, 35), (0, 0, 0, 255)]):
        jpeg.paste(c, (i * 16, 0, (i + 1) * 16, 16))
    jpeg.save("ink1.jpg", quality=100, subsampling=0)
    data = Path("ink1.jpg").read_bytes()
    assert data[2:11] == b"\xff\xee\x00\x0eAdobe"
    Path("ink0.jpg").write_bytes(data[:2] + data[18:])
    src = bytes(
        (3 * (i % 96) + (i // 96) * 6 + ((i % 96) % 19) * (i // 96)) % 256 for i in range(96 * 64 * 3)
    )
    for name in ["progressive", "interlaced", "fake-interlaced"]:
        args = [] if name == "progressive" else ["x264:" + name, "1"]
        run("./x264", name + ".heif", *args, ref="AVC", source=src)
    run("./make")


def original(name, ref, plugin, fmt):
    return run("./read", name + ".heif", plugin, fmt, ref=ref, check=False)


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
    (frame,) = frames
    raw = run(
        "ffmpeg", "-v", "error", "-threads", "1", "-i", path, "-pix_fmt", "+", "-f", "rawvideo", "-"
    ).stdout
    return frame, raw


def compare():
    for name, fields in [("progressive", (0, 0)), ("interlaced", (1, 1)), ("fake-interlaced", (0, 0))]:
        frame, raw = elementary(name + ".h264")
        assert (frame["width"], frame["height"]) == (96, 64)
        assert (frame["interlaced_frame"], frame["top_field_first"]) == fields
        ref = original(name, "AVC", "ffmpeg", "raw")
        assert ref.returncode == 0 and ref.stdout == raw == Path(name + ".ffmpeg").read_bytes()
        assert len(raw) == 9216
        yield name, "ffmpeg", "exact", "ffmpeg-tff" if fields[0] else "ffmpeg-progressive", 0, raw
    for name in ("ink0", "ink1"):
        expected = Image.open(name + ".jpg").convert("RGB").tobytes()
        assert list(expected[:192:48]) == [255, 0, 220, 0]
        for plugin in ["jpeg", "ffmpeg"]:
            ref = original(name, "JPEG", plugin, "rgb")
            assert (
                ref.returncode == 1 and ref.stderr.strip().endswith(b"decode 2/0") and not ref.stdout
            ), ref.stderr[-128:]
            raw = Path(name + "." + plugin).read_bytes()
            delta = max(abs(a - b) for a, b in zip(expected, raw, strict=True))
            assert delta <= int(plugin == "ffmpeg")
            yield name, plugin, "decode-2/0", "Pillow", delta, raw
    indices = [(i // 65 + 2 * i) % 3 for i in range(65 * 47)]
    for k in range(2):
        name = f"index{k}"
        colors = [(255, 13, 7), (8, 254, 62), (49, 22, 253)]
        expected = bytes(c for i in indices for c in colors[i][:: 1 - 2 * k])
        for plugin in ["openjpeg", "ffmpeg"]:
            ref = original(name, "J2K", plugin, "rgb")
            assert ref.returncode == 0 and ref.stdout == bytes(c for i in indices for c in [i] * 3)
            raw = Path(name + "." + plugin).read_bytes()
            assert raw == expected
            yield name, plugin, "gray-indices", "manual-palette", 0, raw
    frame, packed = elementary("ht.j2k")
    assert frame["pix_fmt"] == "rgb48le" and (frame["width"], frame["height"]) == (129, 65)
    # The raw 4:4:4 codestream has no multiple-component transform.
    # FFmpeg returns its three original codes left-aligned in packed words.
    unpacked = bytes().join(
        (int.from_bytes(packed[j : j + 2], "little") >> 6).to_bytes(2, "little")
        for c in range(3)
        for j in range(2 * c, len(packed), 6)
    )
    expected = bytes().join(
        ((x // 16 * 113 + p * 193 + 17 * (y == 64)) % 1024).to_bytes(2, "little")
        for p in range(3)
        for y in range(65)
        for x in range(129)
    )
    assert unpacked == expected
    for plugin in ["openjpeg", "ffmpeg"]:
        ref = original("ht", "J2K", plugin, "raw")
        raw = Path("ht." + plugin).read_bytes()
        assert ref.returncode == 0 and ref.stdout == raw == expected
        yield "ht", plugin, "exact", "source-and-ffmpeg", 0, raw
    for name in ["zlib", "defl", "brotli"]:
        ref = original(name, "UNCOMPRESSED", "auto", "raw")
        raw = Path(name + ".rust").read_bytes()
        assert ref.returncode == 0 and ref.stdout == raw and len(raw) == 3600, (name, ref.stderr[-128:])
        yield name, "unci", "exact", "source-and-tile", 0, raw


if __name__ == "__main__":
    inputs()
    rows = list(compare())
    assert len(rows) == 16
    with Path(sys.argv[1]).open("w", newline="") as out:
        w = csv.writer(out, lineterminator="\n")
        w.writerow("case decoder upstream reference max_delta_rust bytes decoded_sha256".split())
        for *fields, pixels in rows:
            w.writerow([*fields, len(pixels), sha256(pixels).hexdigest()])
    print(len(rows), "codec boundary checks passed")
