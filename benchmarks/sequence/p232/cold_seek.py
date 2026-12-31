#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent repeatability panel for the first resolution switch at 80 ms.

Run every trial in its own host process. Keep no-output and deadline observations.
These trials never replace a missing or different frame in the 127-entry panel.
"""

from argparse import ArgumentParser
from collections import Counter
import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
FRAME = "7c337dd8d6417981dcb7ad844012035a1c18d64675d6b5b83d2014b72326660e"
ATTEMPTS = 16
DEADLINE = 12


def check(condition, *detail):
    if not condition:
        raise ValueError(detail)


def loaded_decoder():
    from seek import Gst

    Gst.init(None)
    plugin = Gst.ElementFactory.find("libde265dec").get_plugin()
    return plugin.get_filename(), plugin.get_version()


def library(file):
    output = subprocess.check_output(["ldd", file], text=True)
    name, = re.findall(r"libde265\.so\.0 => (\S+)", output)
    return Path(name).resolve(strict=True)


def direct(root):
    sync = [root / f"sync-{i}.hevc" for i in (0, 2)]
    expected = [(root / f"base-{i}.yuv").read_bytes() for i in (0, 2)]
    check(list(map(len, expected)) == [24576, 49152] and sha256(expected[1]).hexdigest() == FRAME, "frames")
    output = subprocess.check_output([root / "direct", *sync], timeout=30)
    check(output == b"".join(expected) * 32, "libde265 alternating reset output")
    for item, pixels in zip(sync, expected, strict=True):
        decoded = subprocess.check_output([
            "ffmpeg", "-v", "error", "-nostdin", "-threads", "1", "-i", item,
            "-pix_fmt", "yuv420p", "-f", "rawvideo", "-",
        ], timeout=20)
        check(decoded == pixels, item)
    return sha256(output).hexdigest()


def trial(path):
    env = dict(os.environ, GST_DEBUG="1", GST_DEBUG_NO_COLOR="1")
    env.pop("GST_DEBUG_FILE", None)
    try:
        result = subprocess.run(["/usr/bin/python3", HERE / "seek.py", path, "80"],
                                env=env, capture_output=True, timeout=DEADLINE)
        check(result.returncode == 0, path, result.returncode, result.stderr[-360:])
        sample, = json.loads(result.stdout)
        errors = result.stderr
    except subprocess.TimeoutExpired as exc:
        sample, errors = "timeout", exc.stderr or b""
    # These diagnostics describe the *whole* seek process including shutdown.
    size_error = b"invalid buffer size 24576 < 49152" in errors
    plugin_error = b"libde265-dec.c" in errors and b"Failed to map" in errors
    if isinstance(sample, str):
        check(sample in ("no-output", "no-preroll", "timeout"), path, sample)
        return sample, "", int(size_error), int(plugin_error)
    check(sample == [FRAME, 80_000_000, 40_000_000, 128, 256, 80_000_000], path, sample)
    return "match", sample[0], int(size_error), int(plugin_error)


def main():
    parser = ArgumentParser(description=__doc__)
    for name in ("run", "source", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    plugin, version = loaded_decoder()
    check(library(args.run / "direct") == library(plugin), "different libde265 libraries")
    native = direct(args.run)
    check(sha256(args.source.read_bytes()).hexdigest() ==
          "a68ed4d72c8a798c845910ff29f3a356b0199342075eff446f9cc0a0ba355913", "FATE source")
    paths = [args.source, *(args.run / f"switches-{m}-flat.mp4" for m in ("stsd", "hvc1", "hev1"))]
    rows = []
    for n in range(1, ATTEMPTS + 1):
        for path in paths:
            status, digest, size, mapping = trial(path)
            rows.append(dict(arch=platform.machine(), file=path.name, trial=n, target_ms=80,
                             input_sha256=sha256(path.read_bytes()).hexdigest(), libde265="1.1.3",
                             direct_frames=64, direct_sha256=native, decoder_plugin=version,
                             gst=status, gst_sha256=digest, invalid_size=size, map_error=mapping))
        print(n, Counter((r["file"], r["gst"]) for r in rows), flush=True)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with args.output.open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
