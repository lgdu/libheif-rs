#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read VFR AV1 and HEVC with optional synchronous PCM on Linux."""
import csv
import json
import os
from pathlib import Path
import re
import subprocess

work = Path(os.environ.get("P141_WORK", "target/p141")).resolve()
prefix = Path(os.environ.get("LIBHEIF_PREFIX", "target/libheif-bench/install")).resolve()
os.chdir(work)
durations = [20, 40, 60, 40, 20, 60, 40, 40]
times = [sum(durations[:i]) for i in range(8)]


def run(*args, **env):
    return subprocess.run(args, check=True, capture_output=True, env={**os.environ, **env})


def client(provider, path, mode, expected=durations, **env):
    lib = prefix / "lib" if provider == "original" else work / "build/release"
    search = str(lib) + ":" + os.environ.get("LD_LIBRARY_PATH", "")
    p = run("./client", path, mode, LD_LIBRARY_PATH=search, **env)
    line = p.stderr.decode().splitlines()[-1]
    fields = dict(re.findall(r"(\w+)=(\S+)", line))
    if fields["count"] == "8" and mode == "yuv":
        assert list(map(int, line.split("tracks=")[0].split())) == expected
    return fields, p.stdout


def ffmpeg(path, selector, fmt):
    return run("ffmpeg", "-nostdin", "-v", "error", "-i", path, "-map", selector,
               "-fps_mode", "passthrough", "-f", fmt, "-").stdout


def check(stem, kind):
    path = f"{stem}.{kind}.mp4"
    # Decoder order, frame and time seek, each physical sample, sync, description and clocks.
    run("./interop", stem, path)
    yuv = Path(stem + ".yuv").read_bytes()
    pcm = Path(stem + ".pcm").read_bytes()
    assert ffmpeg(path, "0:v:0", "rawvideo") == yuv
    if pcm:
        assert ffmpeg(path, "0:a:0", "s16le") == pcm
    p = json.loads(run("ffprobe", "-v", "error", "-show_packets", "-show_streams",
                       "-of", "json", path).stdout)
    assert [s["time_base"] for s in p["streams"]] == (["1/1000", "1/48000"] if pcm else ["1/1000"])
    assert [s["duration_ts"] for s in p["streams"]] == ([320, 15360] if pcm else [320])
    ds = []
    for index, expected in enumerate([times, list(range(0, 15360, 1024))] if pcm else [times]):
        packets = [z for z in p["packets"] if z["stream_index"] == index]
        for k in ["dts", "pts"]:
            assert [z[k] for z in packets] == expected
        assert all("K" in z["flags"] for z in packets)
        if index == 0:
            ds = [z.get("duration") for z in packets]
    orig, orig_yuv = client("original", path, "yuv")
    raw, _ = client("rust", path, "raw")
    dec, pixels = client("rust", path, "yuv")
    assert pixels == yuv
    for x in [raw, dec]:
        assert (x["tracks"], x["count"], x["ticks"], x["end"]) == ("1", "8", "320", "13/0")
    flat_ticks, ff_ticks = "", ""
    if kind == "flat":
        assert orig_yuv == pixels and orig == dec
        assert client("original", path, "raw")[0] == raw
    else:
        assert orig["count"] == "0" and orig["end"] == "2/0" and not orig_yuv
        if kind == "rust":
            assert raw == client("original", stem + ".flat.mp4", "raw")[0]
        # Read the packet-preserving output of export_for_player with original libheif.
        exported = path + ".export.mp4"
        assert client("original", exported, "raw")[0] == raw
        assert client("original", exported, "yuv") == (dec, pixels)
        if pcm:
            assert ffmpeg(exported, "0:a:0", "s16le") == pcm
        flat_ticks = dec["ticks"]
        # Also report FFmpeg's direct stream-copy result. libavformat 61
        # substitutes the inferred duration of the final HEVC packet.
        flags = ["-tag:v", "hvc1"] if stem.startswith("hevc") else []
        dst = path + ".ff-flat.mp4"
        run("ffmpeg", "-nostdin", "-v", "error", "-y", "-i", path, "-map", "0",
            "-c", "copy", *flags, "-movie_timescale", "48000", "-video_track_timescale",
            "1000", "-f", "mp4", dst)
        timeline = durations[:-1] + [20] if flags else durations
        ff, out = client("original", dst, "yuv", timeline)
        assert out == pixels and int(ff["ticks"]) == sum(timeline)
        ff_ticks = ff["ticks"]
    cap = client("rust", path, "raw", FRAME_LIMIT="7")[0]
    assert cap["count"] == "0" and cap["end"] == "6/1000"
    return [stem, kind, Path(path).stat().st_size, orig["count"], orig["end"], dec["count"],
            8, 8, len(pcm)//2, 8, 8, 8, sum(a == b for a, b in zip(ds, durations)),
            " ".join("-" if v is None else str(v) for v in ds), raw["checksum"], cap["end"], flat_ticks, ff_ticks]


run("./interop")
rows = []
for name in ("hevc", "hevc-pcm", "av1", "av1-pcm"):
    run("ffmpeg", "-nostdin", "-v", "error", "-y", "-i", name + ".flat.mp4", "-map", "0",
        "-c", "copy", "-movflags", "+frag_keyframe+empty_moov+default_base_moof",
        "-movie_timescale", "48000", "-video_track_timescale", "1000", "-f", "mp4", name + ".ff.mp4")
    for kind in ("flat", "rust", "ff"):
        print(name, kind, flush=True)
        rows.append(check(name, kind))
with open("interop.csv", "w", newline="") as out:
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow("case layout bytes original_frames original_end rust_c_frames rust_frames ffmpeg_frames pcm_frames frame_seeks timestamp_seeks ffprobe_pts_dts ffprobe_matching_durations ffprobe_durations rust_c_raw_hash limit_7 upstream_ticks_after_rust_export upstream_ticks_after_ffmpeg_export".split())
    writer.writerows(rows)
