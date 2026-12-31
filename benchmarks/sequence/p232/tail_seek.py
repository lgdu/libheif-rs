#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Seek to the last P picture with both decoders and the same public input.

An ordered trial retains the original five independent pipelines in one process.
A single trial traces the final pipeline only, including drain and shutdown.
No trial supplies a replacement result for the fixed P23 entry panel.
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

from cold_seek import ATTEMPTS, DEADLINE, HERE, check
from paired_seek import digest, providers_for

ORDER = (80, 120, 160, 280, 440)
END = "e1dc4bcff55eac507b3db5ca6473e55841cc7b96241080b2d153ab918bb1b248"


def pairs(root):
    pictures = [(root / f"base-{i}.yuv").read_bytes() for i in range(4)]
    check(list(map(len, pictures)) == [24576, 24576, 49152, 49152], "size")
    check(sha256(pictures[-1]).hexdigest() == END, "end frame")
    source = [root / f"pair-{i}.hevc" for i in (0, 2)]
    for i, path in zip((0, 2), source, strict=True):
        decoded = subprocess.check_output([
            "ffmpeg", "-v", "error", "-nostdin", "-threads", "1", "-i", path,
            "-pix_fmt", "yuv420p", "-f", "rawvideo", "-",
        ], timeout=20)
        check(decoded == pictures[i] + pictures[i + 1], path)
    decoded = subprocess.check_output([root / "direct", *source, "2"], timeout=30)
    check(decoded == b"".join(pictures) * 32, "direct IDR/P reset")
    return sha256(decoded).hexdigest()


def state(root, ms, sample):
    if isinstance(sample, str):
        check(sample in ("no-output", "no-preroll"), ms, sample)
        return sample
    index = ms // 40 % 4
    image = digest(root / f"base-{index}.yuv")
    expected = [image, ms * 1_000_000, 40_000_000, 128, 128 if index < 2 else 256, ms * 1_000_000]
    check(len(sample) == 6 and re.fullmatch(r"[0-9a-f]{64}", sample[0]) and
          all(isinstance(n, int) for n in sample[1:]), sample)
    # Preserve the whole tuple even when more than one field is different.
    if sample[1] != expected[1] or sample[5] != expected[5]:
        return "different-time"
    if sample[3:5] != expected[3:5]:
        return "different-size"
    if sample[2] != expected[2]:
        return "different-duration"
    return "match" if sample[0] == expected[0] else "different-pixels"


def probe(root, path, times, libraries):
    single = len(times) == 1
    command = ["/usr/bin/python3", HERE / "seek.py"]
    if single:
        command.append("--trace")
    env = dict(os.environ, LD_LIBRARY_PATH=libraries)
    env.pop("GST_DEBUG_FILE", None)
    if single:
        env.update(GST_DEBUG="1", GST_DEBUG_NO_COLOR="1")
    try:
        child = subprocess.run([*command, path, *map(str, times)], env=env, capture_output=True,
                               timeout=DEADLINE if single else 30)
        check(child.returncode == 0, path, child.returncode, child.stderr[-320:])
        samples, log = json.loads(child.stdout), child.stderr
        results = [state(root, ms, item) for ms, item in zip(times, samples, strict=True)]
    except subprocess.TimeoutExpired as exc:
        samples, results, log = [], [], exc.stderr or b""
    last = results[-1] if results else "timeout"
    row = dict(target_ms=times[-1], timeline=" ".join(results), last=last,
               samples=json.dumps(samples, separators=(",", ":")), observed="", phase="",
               decoder="", invalid_size="", map_error="")
    if single:
        events = [json.loads(line[6:]) for line in log.splitlines() if line.startswith(b"trace:")]
        parsed = dict(events)
        row.update(
            observed=state(root, times[-1], parsed["sample"]) if "sample" in parsed else "",
            phase=events[-1][0] if events else "startup",
            decoder=parsed.get("decoder", ""),
            invalid_size=int(b"invalid buffer size 24576 < 49152" in log),
            map_error=int(b"libde265-dec.c" in log and b"Failed to map" in log),
        )
        check(row["decoder"] == "libde265dec", "unexpected decoder", row)
        if results:
            check(row["phase"] == "done" and row["observed"] in (last, ""), row)
        if "sample" in parsed:
            if results:
                check(samples == [parsed["sample"]], row)
            else:
                row["samples"] = json.dumps([parsed["sample"]], separators=(",", ":"))
    return row


def main():
    parser = ArgumentParser(description=__doc__)
    for option in ("run", "source", "upstream", "rust", "output"):
        parser.add_argument("--" + option, type=Path, required=True)
    parser.add_argument("--attempts", type=int, default=ATTEMPTS)
    args = parser.parse_args()
    check(args.attempts > 0, "no trials")
    version, providers, env, hashes, controls = providers_for(args, pairs)
    cases = [(args.source, (120,))]
    for name in ("stsd", "hvc1", "hev1"):
        path = args.run / f"switches-{name}-flat.mp4"
        cases.extend([(path, (440,)), (path, ORDER)])
    rows = []
    for attempt in range(1, args.attempts + 1):
        for path, times in cases:
            order = list(providers) if attempt % 2 else list(reversed(providers))
            for position, provider in enumerate(order, 1):
                row = probe(args.run, path, times, env[provider])
                rows.append(dict(arch=platform.machine(), file=path.name, trial=attempt, position=position,
                                 mode="single" if len(times) == 1 else "ordered", provider=provider,
                                 input_sha256=digest(path), decoder_sha256=hashes[provider],
                                 direct_frames=128, direct_sha256=controls[provider], plugin=version, **row))
        print(attempt, Counter((r["provider"], r["last"]) for r in rows), flush=True)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with args.output.open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
