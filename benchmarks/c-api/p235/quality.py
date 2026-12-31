# SPDX-License-Identifier: LGPL-3.0-or-later
"""Locate the first visible difference, including at adjacent HEVC quality levels."""

from hashlib import sha256
import os
from pathlib import Path
from struct import unpack_from
import sys

import numpy as np

from common import CODECS, LIBS, OK, ROOT, WORK, check, one, run, save

sys.path.insert(0, str(ROOT / "benchmarks/libheif"))
from fidelity import planar_pattern  # noqa: E402


def independent():
    run(WORK / "quality")
    rows = []
    color, alpha = [np.fromfile(WORK / name, dtype="<u2") for name in ("420h.yuv", "g10.yuv")]
    for codec in CODECS:
        for i in range(4):
            filename = f"independent-{i}.{codec}"
            a, b = [
                one(side, "probe", filename, "decode", 0, 0, 0, 99, 99, side + ".yuv") for side in LIBS
            ]
            check(a == b and a[5] == OK and not a[7], filename, a, b)
            raw = np.fromfile(WORK / "upstream.yuv", dtype="<u2")
            check(np.array_equal(raw, np.fromfile(WORK / "rust.yuv", dtype="<u2")), filename)
            for plane, requested, src, dst in [
                ("YUV", i & 1, color, raw[: color.size]),
                ("Alpha", i >> 1, alpha, raw[color.size :]),
            ]:
                check(
                    dst.shape == src.shape and int(np.array_equal(src, dst)) == requested,
                    filename,
                    plane,
                )
                rows.append(
                    (
                        codec,
                        i,
                        plane,
                        requested,
                        src.size,
                        int(np.count_nonzero(src != dst)),
                        int(np.abs(src.astype(int) - dst).max()),
                    )
                )
    save("lossless", "codec switches plane lossless samples changed max_abs", rows)


def annexb(config, packet):
    """Convert exactly one hvcC sample to an independent Annex B input."""
    chunks = []

    def take(data, pos, width):
        size = int.from_bytes(data[pos : pos + width], "big")
        pos += width
        check(size > 1 and pos + size <= len(data), pos, width, size)
        chunks.append(data[pos : pos + size])
        return pos + size

    pos = 23
    for _ in range(config[22]):
        count = unpack_from(">H", config, pos + 1)[0]
        pos += 3
        for _ in range(count):
            pos = take(config, pos, 2)
    check(pos == len(config), pos, len(config))
    pos = 0
    while pos < len(packet):
        pos = take(packet, pos, 1 + (config[21] & 3))
    return b"".join(b"\0\0\0\1" + nal for nal in chunks)


def decode(side, depth, w, h):
    result = one(side, "probe", "q.heic", "decode", 0, 0, 0, 99, 99, "q.read")
    check(result[5] == OK and result[6] == "0.3.0", side, result)
    return visible("q.read", depth, w, h)


def visible(name, depth, w, h):
    data = np.fromfile(WORK / name, dtype="u1" if depth == 8 else "<u2")
    check(data.size == 3 * w * h and data.max() < (1 << depth), name, data.shape, w, h)
    return data.astype(np.int32).reshape((3, h, w))


def extra(directory):
    # Verify that the optional comparison process really resolves this exact object.
    lib = Path(directory).resolve() / "libde265.so.0"
    search = f"{lib.parent}:{os.environ.get('LD_LIBRARY_PATH', '')}"
    dependency = run("ldd", WORK / "rust/libheif.so.1", env=dict(os.environ, LD_LIBRARY_PATH=search))
    (path,) = [line.split()[2] for line in dependency if "libde265.so.0 =>" in line]
    check(lib.samefile(path), lib, path)
    return search


def compare(base, who, ref, image):
    for channel, src, dst in zip("YUV", ref, image, strict=True):
        delta = np.abs(src - dst)
        pos = np.argwhere(delta)
        y, x = pos[0] if len(pos) else (-1, -1)
        yield (
            *base,
            who,
            channel,
            len(pos),
            delta.max(),
            x,
            y,
            src[y, x] if len(pos) else "",
            dst[y, x] if len(pos) else "",
        )


def adjacent():
    search = extra(os.environ["P235_DE265_RS"]) if os.environ.get("P235_DE265_RS") else None
    version = run("ffmpeg", "-version")[0].split()[2]
    rows = []
    for w, h in ((5, 3), (129, 97)):
        for pattern in ("gradient", "noise"):
            for depth in (8, 10, 12):
                fmt = "yuv444p" + (f"{depth}le" if depth != 8 else "")
                with (WORK / "q.yuv").open("wb") as f:
                    planar_pattern(f, (w, h), pattern, fmt)
                for q in (0, *range(15, 24)):
                    run(WORK / "quality", w, h, depth, q)
                    nal = annexb(*((WORK / f"q.{ext}").read_bytes() for ext in ("config", "packet")))
                    (WORK / "q.h265").write_bytes(nal)
                    run(
                        "ffmpeg",
                        "-hide_banner",
                        "-nostdin",
                        "-loglevel",
                        "error",
                        "-xerror",
                        "-y",
                        "-threads",
                        "1",
                        "-f",
                        "hevc",
                        "-i",
                        "q.h265",
                        "-vf",
                        f"crop={w}:{h}:0:0:exact=1",
                        "-frames:v",
                        "1",
                        "-threads",
                        "1",
                        "-f",
                        "rawvideo",
                        "q.raw",
                    )
                    original = decode("upstream", depth, w, h)
                    rs = decode("rust", depth, w, h)
                    check(np.array_equal(original, rs), w, h, depth, pattern, q)
                    common = (w, h, pattern, depth, q, sha256(nal).hexdigest())
                    (xversion,) = run(WORK / "reconstruct", w, h, depth, q)
                    check(
                        nal == (WORK / "x265.h265").read_bytes(),
                        xversion,
                        "different HEVC payload",
                        common,
                    )
                    recon = visible("x265.yuv", depth, w, h)
                    independent = visible("q.raw", depth, w, h)
                    rows.extend(compare(common, "ffmpeg-" + version, original, independent))
                    rows.extend(compare(common, "x265-" + xversion, original, recon))
                    rows.extend(compare(common, "ffmpeg-vs-x265", recon, independent))
                    if search:
                        before = os.environ["LD_LIBRARY_PATH"]
                        try:
                            os.environ["LD_LIBRARY_PATH"] = search
                            decoder = decode("rust", depth, w, h)
                        finally:
                            os.environ["LD_LIBRARY_PATH"] = before
                        rows.extend(compare(common, "libde265-rs", original, decoder))
                        rows.extend(compare(common, "rs-vs-ffmpeg", independent, decoder))
                        rows.extend(compare(common, "rs-vs-x265", recon, decoder))
                        check(np.array_equal(recon, decoder), "libde265-rs reconstruction", common)
    check(len(rows) == 360 * (6 if search else 3), len(rows))
    save(
        "quality",
        "width height pattern depth q annexb_sha256 decoder channel changed max_abs x y reference result",
        rows,
    )


if __name__ == "__main__":
    independent()
    adjacent()
