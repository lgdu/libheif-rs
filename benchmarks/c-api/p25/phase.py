# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read SIZ, tile spans and component coordinates independently of the HEIF APIs."""
from collections import Counter
from hashlib import sha256
from struct import unpack_from
import subprocess

from common import WORK, check, run
from records import save
from reversible import original


def ceil(n, d):
    return (n + d - 1) // d


def geometry(packet, f, w, h, x, y, drop):
    check(packet[:4] == bytes.fromhex("ff4fff51"))
    flags, right, bottom, left, top, tw, th, tx, ty, n = unpack_from(">H8IH", packet, 6)
    check((right, bottom, left, top) == (x+w, y+h, x, y) and flags & 0x4000)
    check((tw, th, tx, ty) == ((80, 64, 3, 3) if w == 137 else (81, 63, 2, 4)))
    tiles = ceil(right - tx, tw) * ceil(bottom - ty, th)
    check(tiles == 4)
    sx, sy = dict(I400=(1, 1), I420=(2, 2), I422=(2, 1), I444=(1, 1))[f[:4]]
    depth = int(f.partition("p")[2] or 8)
    check(n == (1 if f.startswith("I400") else 3))
    samples, rects = 0, []
    for i in range(n):
        prec, dx, dy = unpack_from(">BBB", packet, 42 + 3*i)
        check(prec == depth-1 and (dx, dy) == ((sx, sy) if i else (1, 1)))
        u, v = dx << drop, dy << drop
        a, b = ceil(x, u), ceil(y, v)
        pw, ph = ceil(right, u)-a, ceil(bottom, v)-b
        rects.append(f"{a}+{b}:{pw}x{ph}.{depth}")
        samples += pw * ph
    return ",".join(rects), samples, depth, int(x % sx != 0 or y % sy != 0)


def direct_ffmpeg(packet, expected, depth):
    # No pixel conversion. FFmpeg exposes a dense layout without reference origin.
    child = subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-threads", "1", "-c:v", "jpeg2000",
                            "-i", packet, "-frames:v", "1", "-threads", "1", "-f", "rawvideo", "-"],
                           cwd=WORK, timeout=20, capture_output=True)
    if child.returncode or not child.stdout:
        return "decode-error"
    if len(child.stdout) != len(expected):
        return "different-size"
    fmt = run("ffprobe", "-v", "error", "-show_entries", "stream=pix_fmt",
              "-of", "csv=p=0", packet)[0]
    raw = child.stdout
    # COD has no component transform. FFmpeg represents the full-size
    # planes as packed RGB, with 10/12 bits left justified for RGB48.
    if fmt == "rgb24":
        raw = b"".join(raw[i::3] for i in range(3))
    elif fmt in ("rgb48le", "gray16le"):
        planes = 3 if fmt == "rgb48le" else 1
        values = memoryview(raw).cast("H")
        raw = b"".join((v >> (16 - depth)).to_bytes(2, "little")
                       for i in range(planes) for v in values[i::planes])
    return "exact" if raw == expected else "different"


def cases():
    lines = run("./phase", timeout=180)
    check(len(lines) == 384)
    seen, counts = set(), Counter()
    for line in lines:
        key, fmt, w, h, x, y, d, shape, dense, ff = line.split()
        w, h, x, y, d = map(int, (w, h, x, y, d))
        seen.add((key, d))
        file = key + ".j2k"
        computed, n, bits, phased = geometry((WORK / file).read_bytes(), fmt, w, h, x, y, d)
        check(computed == shape, key, d, computed, shape)
        output = (WORK / f"{key}-{d}.bin").read_bytes()
        check(len(output) == n * ceil(bits, 8))
        jph = subprocess.run(["./levels", file, str(d)], cwd=WORK, capture_output=True, timeout=20, check=True)
        rects, low, high = jph.stderr.decode().split()
        check(shape == rects, key, d, shape, rects)
        opj = subprocess.check_output(["./openjpeg", "layers", file, "1", str(d)], cwd=WORK, timeout=20)
        check(opj == output == jph.stdout, key, d, len(opj), len(output), len(jph.stdout))
        orig = plugin = direct = ""
        if d == 0:
            ref = b"".join(((i * 1879 + i // 73 * 571 + 97) % (1 << bits)).to_bytes(
                ceil(bits, 8), "little") for i in range(n))
            check(ref == output and low == high == "0", key)
            orig = original(key, "OpenJPH", "openjpeg", ref, fmt)
            plugin = original(key, "OpenJPH", "ffmpeg", ref, fmt)
            direct = direct_ffmpeg(file, ref, bits)
            check(dense == ("phased" if phased else "exact"), key, dense, phased)
            check((ff == "phased") == bool(phased), key, ff)
            check(orig in ("exact", "decode 7/0"), key, orig)
            if ff == "exact":
                check(plugin == direct == "exact", key, direct, plugin)
            if ff == "unverified":
                check(direct != "exact" and plugin != "exact", key, direct, plugin)
            counts[(dense, ff, orig, plugin, direct)] += 1
        yield (fmt, w, h, x, y, d, phased, shape, len(output), sha256(output).hexdigest(),
               "exact", "exact", low, high, dense if not d else "", ff if not d else "", orig, plugin, direct)
    check(len(seen) == 384)
    print("HTJ2K full resolution", counts)


if __name__ == "__main__":
    save("phase", "format width height x y discard source_phase components bytes rust_sha256 openjpeg openjph "
         "low high rust_dense rust_ffmpeg upstream_openjpeg upstream_ffmpeg direct_ffmpeg", cases())
