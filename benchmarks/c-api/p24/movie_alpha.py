# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare active YUV and alpha per frame, independent of padding or box order."""
from hashlib import sha256
import os
import re
import subprocess

from common import CODECS, LIBS, WORK, check
from panels import save


def call(side, *args):
    lib = LIBS[side]
    env = dict(os.environ, LD_LIBRARY_PATH=f"{lib}:{os.environ['LD_LIBRARY_PATH']}")
    return subprocess.run([WORK / "movie_alpha", lib / "libheif.so.1", *map(str, args)], env=env,
                          cwd=WORK, check=True, stdout=subprocess.PIPE, timeout=60).stdout


def plane(n, i):
    side = 64 if i in (0, 3) else 32
    return bytes((x*(3+i) + y*(7-i) + i*19 + n*(53+i)) % 256 for y in range(side) for x in range(side))


def digest(data):
    return sha256(data).hexdigest()


def vui(path, lane=0):
    trace = subprocess.run(["ffmpeg", "-hide_banner", "-nostdin", "-i", path, "-map", f"0:v:{lane}", "-c", "copy",
                            "-bsf:v", "trace_headers", "-f", "null", "-"], stderr=subprocess.PIPE,
                           text=True, check=True, timeout=30).stderr
    def value(field):
        values = set(re.findall(r"\bvui_" + field + r"\s+[01]+ = (\d+)", trace))
        check(len(values) == 1, path, field, values)
        return values.pop()
    return value("time_scale") + "/" + value("num_units_in_tick")


def compare(codec, case, quality, alpha, mode):
    images = {}
    rates = {}
    for label in (*LIBS, "control") if codec == "heic" else LIBS:
        control = int(label == "control")
        writer = "upstream" if control else label
        path = WORK / f"movie-{label}.{codec}"
        call(writer, path, control, int(codec == "avif"), quality, alpha, mode)
        a, b = [call(reader, path, control) for reader in LIBS]
        check(a == b and len(a) == 3 * 10240, codec, case, writer, "readers disagree")
        images[label] = a
        rates[label] = vui(path) if codec == "heic" else "-"
    if codec == "heic":
        check(rates == {"upstream": "40/1000", "rust": "1000/40", "control": "1000/40"}, case, rates)

    for n in range(3):
        for name, start, end, channels in (("color", 0, 6144, (0, 1, 2)), ("alpha", 6144, 10240, (3,))):
            ref = b"".join(plane(n, i) for i in channels)
            up, rust, *control = [x[n*10240 + start:n*10240 + end] for x in images.values()]
            same_rate = control[0] if control else up
            check(same_rate == rust, codec, case, n, name, "same frame rate")
            check((up == ref) == (rust == ref), codec, case, n, name, "lossless state")
            if mode == 2 or (name == "alpha" and mode in (1, 3)):
                check(rust == ref, codec, case, n, name, "lost lossless samples")
            yield (codec, case, quality, alpha, mode, n, name, len(ref), int(up == ref), int(rust == ref),
                   int(up == rust), digest(up), digest(rust), int(same_rate == rust),
                   rates["upstream"], rates["rust"], rates.get("control", "-"))


def generate():
    for codec in CODECS:
        for q in (25, 50, 82):
            yield from compare(codec, f"inherited-{q}", q, -1, 0)
        yield from compare(codec, "both-lossless", 50, -1, 2)
    for a in (18, 79):
        yield from compare("avif", f"override-{a}", 50, a, 0)
    yield from compare("avif", "alpha-lossless", 50, -1, 1)
    yield from compare("avif", "alpha-reset", 50, -1, 3)
    yield from compare("avif", "alpha-range", 50, -1, 4)
    yield from compare("avif", "shared-range", 50, -1, 5)


if __name__ == "__main__":
    save("movie-alpha", "codec case quality override mode frame plane samples original_lossless rust_lossless "
         "same original_sha256 rust_sha256 rate_control_match original_vui rust_vui control_vui", generate())
