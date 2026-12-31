#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare physical packets, display times and visible planes separately."""

import argparse
import csv
import hashlib
import json
import os
import subprocess
from collections import defaultdict
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent


def inputs(source, fetch, manifest=HERE/"inputs.csv"):
    source.mkdir(parents=True, exist_ok=True)
    with manifest.open(newline="") as src:
        for row in csv.DictReader(src):
            path = source / row["file"]
            if not path.exists() and fetch:
                subprocess.run(
                    [
                        "curl",
                        "-q",
                        "-fsSL",
                        "--proto",
                        "=https",
                        "--proto-redir",
                        "=https",
                        "--max-filesize",
                        row["bytes"],
                        "--retry",
                        "3",
                        "--max-time",
                        "90",
                        row["url"],
                        "-o",
                        path.with_suffix(".part"),
                    ],
                    check=True,
                )
                path.with_suffix(".part").replace(path)
            if (
                path.stat().st_size != int(row["bytes"])
                or hashlib.sha256(path.read_bytes()).hexdigest() != row["sha256"]
            ):
                raise ValueError(f"input digest mismatch for {path.name}")
            yield path


def capture(cmd, lib=None):
    env = os.environ.copy()
    if lib:
        env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, [str(lib), env.get("LD_LIBRARY_PATH")]))
    packets, frames = [], []
    status = None
    with subprocess.Popen(cmd, stdout=subprocess.PIPE, env=env) as proc:
        stream = proc.stdout
        while line := stream.readline():
            fields = line.decode("ascii").strip().split()
            if fields[0] in ("packet", "frame", "image"):
                values = list(map(int, fields[1:]))
                if fields[0] == "image":
                    _, _, w, h, depth = values
                    values.append(w * h * 3 // 2 * (1 + (depth > 8)))
                size = values[-1]
                assert 0 < size <= 8 * 1024 * 1024
                data = stream.read(size)
                assert len(data) == size
                values.append(hashlib.sha256(data).hexdigest())
                (packets if fields[0] == "packet" else frames).append(values)
            else:
                assert status is None
                status = " ".join(fields)
        if proc.wait() or status is None:
            raise RuntimeError(f"bad exit from {cmd}")
    return packets, frames, status


def ffprobe(path):
    # Physical packets. FFmpeg can expose negative DTS for signed ctts,
    # whereas the container clock begins at zero. Compare deltas AND keep
    # the origin so an edit-list change cannot hide behind normalization.
    obj = json.loads(
        subprocess.check_output(
            [
                "ffprobe",
                "-v",
                "error",
                "-ignore_editlist",
                "1",
                "-show_packets",
                "-show_streams",
                "-show_entries",
                "stream=codec_name,time_base,sample_rate,channels:packet=stream_index,dts,pts,duration,flags,data_hash",
                "-show_data_hash",
                "sha256",
                "-of",
                "json",
                path,
            ],
            timeout=60,
        )
    )
    groups = defaultdict(list)
    for p in obj["packets"]:
        groups[p["stream_index"]].append(p)
    return obj["streams"], groups


def packet_results(path, packets):
    streams, physical = ffprobe(path)
    assert set(physical) == set(p[0] for p in packets)
    rows = []
    for i, track in enumerate(streams):
        observed = physical[i]
        expected = [p for p in packets if p[0] == i]
        assert len(observed) == len(expected), (path, i, len(observed), len(expected))
        d0 = observed[0]["dts"]
        p0 = min(a["pts"] for a in observed)
        checked = 0
        for j, (a, b) in enumerate(zip(observed, expected, strict=True)):
            _, scale, _, dts, pts, delta, _, key, _, digest = b
            assert Fraction(track["time_base"]) == Fraction(1, scale)
            assert a["data_hash"].split(":")[1].lower() == digest, (path, i, j, "data")
            assert (a["dts"] - d0, a["pts"] - p0, int("K" in a["flags"])) == (dts, pts, key), (
                path,
                i,
                j,
                a,
                b,
            )
            if "duration" in a:
                assert delta == a["duration"], (path, i, j, a, b)
                checked += 1
            elif j + 1 < len(expected):
                assert delta == observed[j + 1]["dts"] - a["dts"]
                checked += 1
        rows.append(
            dict(
                track=i,
                codec=track["codec_name"],
                scale=expected[0][1],
                descriptions=len({p[2] for p in expected}),
                packets=len(expected),
                sync=sum(p[7] for p in expected),
                dts_origin=d0,
                pts_origin=p0,
                bytes_dts_pts_sync_equal=len(expected),
                duration_checked=checked,
                packet_digest=hashlib.sha256("".join(p[-1] for p in expected).encode()).hexdigest(),
            )
        )
    return rows, streams


def ffmpeg(path, *options):
    return subprocess.check_output(
        ["ffmpeg", "-nostdin", "-v", "error", "-threads", "1", "-i", path, *options, "-"], timeout=120
    )


def presentation(path, streams, frames):
    out = ffmpeg(
        path,
        "-map",
        "0:v:0",
        "-fps_mode",
        "passthrough",
        "-noautoscale",
        "-f",
        "framehash",
        "-hash",
        "sha256",
    )
    tb = None
    display = []
    for line in out.decode("ascii").splitlines():
        if line.startswith("#tb 0:"):
            tb = Fraction(line.split(":")[1].strip())
        if line.startswith("0,"):
            _, _, pts, duration, size, digest = map(str.strip, line.split(",")[:6])
            display.append((int(pts) * tb, int(duration) * tb, int(size), digest))
    exact = times = 0
    for a, b in zip(display, frames):
        scale, _, pts, dt = b[:4]
        times += int(a[0] == Fraction(pts, scale) and a[1] == Fraction(dt, scale))
        exact += int(a[2:] == tuple(b[-2:]))
    audio_count = 0
    audio_hash = ""
    if len(streams) > 1:
        pcm = ffmpeg(path, "-map", "0:a:0", "-f", "s32le")
        audio_count = len(pcm) // (4 * streams[1]["channels"])
        audio_hash = hashlib.sha256(pcm).hexdigest()
    return dict(
        frames=len(frames),
        ffmpeg=len(display),
        pts_duration_equal=times,
        visible_equal=exact,
        pcm_samples=audio_count,
        pcm_sha256=audio_hash,
    )


def write(report, name, records):
    with (report / f"{name}.csv").open("w", newline="") as f:
        dest = csv.DictWriter(f, fieldnames=records[0].keys(), lineterminator="\n")
        dest.writeheader()
        dest.writerows(records)


def ordered(reference, decoded):
    # An output can recur in the sequence. Count matches in playback order,
    # never use set membership or pair frames across different files.
    it = iter(enumerate(reference))
    matched = []
    for frame in decoded:
        index = next((i for i, value in it if value == frame), None)
        if index is None:
            break
        matched.append(index)
    return matched


def compare(args):
    packets_report, display_report, c_report = [], [], []
    for path in inputs(args.media, args.fetch):
        folder = args.run / path.name
        folder.mkdir(exist_ok=True)
        packets, frames, status = capture([args.run / "real", path, folder])
        switch = path.name == "switch.mov"
        assert len(frames) == (4 if switch else 82)
        if switch:
            assert [p[2] for p in packets] == [1, 1, 2, 2]
            assert [f[5] for f in frames] == [128, 128, 256, 256]
        else:
            assert sum(p[7] for p in packets if p[0] == 0) == 1
        assert status == f"verified {len(packets)} {len(frames)} {24 if switch else 30}"
        _, abi, code = capture([args.run / "ref", path], args.rust)
        assert code == "end" and len(abi) == len(frames), (path, code, len(abi))
        # Raw native planes and libheif's color-range conversion can differ.
        # Compare the former with FFmpeg, the latter with the same C request.
        assert all(a[:-1] == [b[0], *b[3:-1]] for a, b in zip(abi, frames, strict=True))
        original_pcm = None
        for variant in ("input", "player", "time", "sync"):
            media = path if variant == "input" else folder / f"{variant}.mp4"
            key = dict(file=path.name, variant=variant)
            rows, streams = packet_results(media, packets)
            packets_report.extend({**key, **row} for row in rows)
            result = presentation(media, streams, frames)
            if variant == "input":
                original_pcm = result["pcm_sha256"]
            assert result["pcm_sha256"] == original_pcm, (key, "decoded audio changed")
            assert result["ffmpeg"] == result["pts_duration_equal"] == len(frames), (key, result)
            # Some libavformat releases omit NEW_EXTRADATA on a tfhd
            # description change. The flat player export must be exact.
            assert result["visible_equal"] == len(frames) or (
                switch and variant in ("time", "sync") and result["visible_equal"] == 2
            ), (key, result)
            display_report.append(
                {**key, **result, "seek_checks": int(status.split()[-1]) if variant == "input" else 0}
            )
            if variant not in ("input", "player"):
                continue
            _, upstream, outcome = capture([args.run / "ref", media], args.reference)
            matched = ordered(abi, upstream)
            if variant == "player":
                assert len(matched) == len(upstream) > 0, (key, outcome, len(matched), len(upstream))
            assert len(matched) == len(upstream), (key, outcome)
            c_report.append(
                {
                    **key,
                    "rust_source": len(abi),
                    "upstream": len(upstream),
                    "upstream_status": outcome,
                    "planes_and_duration_equal": len(matched),
                    "source_frames_missing": ",".join(
                        str(i) for i in range(len(abi)) if i not in matched
                    )
                    if matched
                    else "all",
                }
            )
        print(path.name, status, flush=True)
    args.report.mkdir(parents=True, exist_ok=True)
    write(args.report, "packets", packets_report)
    write(args.report, "presentation", display_report)
    write(args.report, "sequence-c", c_report)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("media", "run", "reference", "rust", "report"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--fetch", action="store_true", help="fetch missing public inputs after opt-in")
    compare(parser.parse_args())
