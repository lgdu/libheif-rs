#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Seek from a cold player, separately from a continuous decode or packet comparison."""

from fractions import Fraction
import json
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "p221"))
from compare import capture, write, ordered  # noqa: E402


def ffmpeg(path, ms=None):
    seek = [] if ms is None else ["-ss", f"{ms / 1000:.3f}"]
    frames = [] if ms is None else ["-frames:v", "1"]
    process = subprocess.run(
        [
            "ffmpeg",
            "-v",
            "error",
            "-nostdin",
            "-copyts",
            *seek,
            "-threads",
            "1",
            "-i",
            path,
            "-map",
            "0:v:0",
            *frames,
            "-fps_mode",
            "passthrough",
            "-noautoscale",
            "-enc_time_base",
            "1:90000",
            "-f",
            "framehash",
            "-hash",
            "sha256",
            "-",
        ],
        capture_output=True,
        text=True,
        timeout=30,
    )
    if process.returncode != 0:
        if ms is None:
            raise RuntimeError(process.stderr[:240])
        return []
    output = []
    for line in process.stdout.splitlines():
        if line.startswith("0,"):
            _, _, pts, duration, size, digest = map(str.strip, line.split(",")[:6])
            output.append((digest, Fraction(int(pts), 90), Fraction(int(duration), 90), int(size)))
    return output


def gst_seek(path, times):
    try:
        results = json.loads(
            subprocess.check_output(
                ["/usr/bin/python3", HERE / "seek.py", path, *map(str, times)], timeout=30
            )
        )
    except subprocess.TimeoutExpired:
        return ["timeout"] * len(times)
    assert len(times) == len(results)
    return [
        r
        if isinstance(r, str)
        else (
            r[0],
            Fraction(r[1], 10**6),
            "" if r[2] == 2**64 - 1 else Fraction(r[2], 10**6),
            r[3] * r[4] * 3 // 2,
            Fraction(r[5], 10**6),
        )
        for r in results
    ]


def seek_result(player, actual, expected, after):
    if isinstance(actual, str):
        return {player: actual, player + "_ms": "", player + "_duration_ms": "", player + "_sha256": ""}
    digest, time, duration, size, *_ = actual
    if not expected:
        state = "next-frame" if after and digest == after[0] and time >= after[1] else "gap-output"
    elif digest != expected[0] or size != expected[3]:
        state = "different-pixels"
    elif time != expected[1]:
        state = "different-pts"
    else:
        state = "match"
    return {
        player: state,
        player + "_ms": time,
        player + "_duration_ms": duration,
        player + "_sha256": digest,
    }


def fixtures(base):
    for mode in ("stsd", "hev1", "hvc1"):
        for cut in ("flat", "time", "sync"):
            yield base / f"switches-{mode}-{cut}.mp4", [80, 120, 160, 280, 440]
    for codec in ("hevc", "av1"):
        for cut in ("flat", "time", "sync"):
            yield base / f"{codec}-unequal-{cut}.mp4", [71, 191, 480, 605, 925]
        for audio in (0, 1):
            for fill in ["", ".filled"]:
                yield base / "gaps" / f"{codec}-20-{audio}{fill}.mp4", [80, 100, 220, 300, 320]
            yield base / "gaps" / f"{codec}-0-{audio}.mp4", [80, 200, 280]


def check(args):
    seeks, whole = [], []
    base = args.run
    for path, times in fixtures(base):
        packets, frames, _ = capture([base / "real", path, "-"])
        reference = [
            (f[-1], Fraction(f[2] * 1000, f[0]), Fraction(f[3] * 1000, f[0]), f[-2]) for f in frames
        ]
        actual = ffmpeg(path)
        _, rust, end = capture([base / "ref", path], args.rust)
        assert end == "end" and len(rust) == len(frames), (path.name, len(rust), end)
        _, upstream, status = capture([base / "ref", path], args.reference)
        matches = ordered(rust, upstream)
        assert len(matches) == len(upstream), path
        gstate, gst = "not-run", []
        if args.gst:
            gstate, gst = json.loads(
                subprocess.check_output(
                    ["/usr/bin/python3", HERE.parent / "gst_player.py", path], timeout=30
                )
            )
        expected = {(d, t) for d, t, _, _ in reference}
        fftime = {(d, t) for d, t, _, _ in actual}
        gsttime = {(g[0], Fraction(g[1], 10**6)) for g in gst}
        last, at, dt, _ = reference[-1]
        whole.append(
            dict(
                file=path.name,
                packets=len(packets),
                frames=len(reference),
                rust_c=len(rust),
                libheif_c=len(upstream),
                libheif_status=status,
                ffmpeg_frames=len(actual),
                ffmpeg_pts_pixels=len(expected & fftime),
                gst_status=gstate,
                gst_frames=len(gst),
                gst_pts_pixels=len(expected & gsttime),
                last_ms=at,
                duration_ms=dt,
                ffmpeg_last=int(bool(actual and actual[-1][:2] == (last, at))),
                gst_last=int(bool(gst and gst[-1][0] == last and gst[-1][1] == at * 10**6)),
            )
        )
        if "-hev1-" in path.name or ".filled." in path.name:
            assert len(actual) == len(reference) and fftime == expected and whole[-1]["ffmpeg_last"]
            if args.gst:
                assert gstate == "eos" and len(gst) == len(reference) and gsttime == expected
                assert whole[-1]["gst_last"]
        gst_samples = gst_seek(path, times) if args.gst else ["not-run"] * len(times)
        for ms, g in zip(times, gst_samples, strict=True):
            f = ffmpeg(path, ms)
            expected = next((r for r in reference if r[1] <= ms < r[1] + r[2]), None)
            after = next((r for r in reference if r[1] > ms), None)
            assert expected is None or expected[1] == ms
            row = dict(
                file=path.name,
                target_ms=ms,
                expect="image" if expected else "gap",
                expected_ms=expected[1] if expected else "",
                expected_duration_ms=expected[2] if expected else "",
                reference_sha256=expected[0] if expected else "",
                **seek_result("ffmpeg", f[0] if f else "no-output", expected, after),
                **seek_result("gst", g, expected, after),
                gst_raw_ms="" if isinstance(g, str) else g[4],
            )
            if "-hev1-" in path.name or ".filled." in path.name:
                assert row["ffmpeg"] == "match", (path, ms, row["ffmpeg"])
            seeks.append(row)
        print(
            path.name,
            len(reference),
            len(actual),
            len(gst),
            *[f"{r['ffmpeg']}/{r['gst']}" for r in seeks[-len(times) :]],
            flush=True,
        )
    write(args.report, "p232-players", whole)
    write(args.report, "p232-entry", seeks)
