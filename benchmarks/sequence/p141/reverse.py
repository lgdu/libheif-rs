#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare FFmpeg-authored HEVC/AV1 + AAC fragments against the Rust reader.

Run python3 benchmarks/sequence/p141/reverse.py [--check]. The probe needs
FFmpeg with libx265 and libaom, ffprobe, cargo and rustc. All media is temporary.
"""
import argparse
import csv
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

SOURCE = Path(__file__).resolve()
ROOT = SOURCE.parents[3]
FIELDS = ("ffmpeg video movflags moofs video_timebase audio_timebase video_min_pts "
          "video_first_dts audio_min_pts audio_first_dts video_packets audio_packets "
          "matching_bytes_sync_normalized_pts_dts")
LAYOUTS = ("+frag_keyframe", "+frag_keyframe+delay_moov",
           "+frag_keyframe+empty_moov+default_base_moof",
           "+frag_keyframe+empty_moov+negative_cts_offsets")
ENCODERS = {
    "hevc": ("-c:v", "libx265", "-tag:v", "hvc1", "-preset", "superfast",
             "-x265-params", "pools=none:frame-threads=1:bframes=2:log-level=error"),
    "av1": ("-c:v", "libaom-av1", "-cpu-used", "8", "-threads", "1"),
}


def run(directory, *args, **env):
    return subprocess.check_output(args, cwd=directory, stdin=subprocess.DEVNULL,
                                   env={**os.environ, **env}, timeout=600)


def build(work):
    lines = run(ROOT, "cargo", "build", "--locked", "--offline", "-p", "heif-core",
                "--target-dir", work, "--message-format=json-render-diagnostics",
                CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="0")
    lib, = [Path(path) for record in map(json.loads, lines.splitlines())
            if record["reason"] == "compiler-artifact" and record["target"]["name"] == "heif_core"
            for path in record["filenames"] if path.endswith(".rlib")]
    program = work / "reverse-probe"
    run(ROOT, "rustc", "--edition=2024", SOURCE.with_suffix(".rs"),
        "-L", f"dependency={lib.parent}", "--extern", f"heif_core={lib}", "-o", program)
    return program


def compare(folder, name, codec, program, priming=False):
    def packets(*options):
        return json.loads(run(folder, "ffprobe", "-v", "error", "-of", "json", "-show_entries",
                              "stream=codec_name,time_base:packet=stream_index,pts,dts,pos,size,flags",
                              *options, name))
    # elst changes FFmpeg's packet selection. Keep its default view in the
    # report too, but only compare physical samples to a physical demux.
    report = packets("-ignore_editlist", "1") if priming else packets()
    extra = []
    if priming:
        default = packets()["packets"]
        extra = [sum(p["stream_index"] == i for p in default) for i in (0, 1)]
    streams = report["streams"]
    lines = run(folder, program, name, "priming" if priming else "physical").splitlines()
    moofs, video_hz, audio_hz = map(int, lines[0].split())
    if moofs < 1 or [s["codec_name"] for s in streams] != [codec, "aac"]:
        raise ValueError(f"{name}: unexpected fragments or streams")
    rows = [list(map(int, line.split())) for line in lines[1:]]
    if len(rows) != len(report["packets"]):
        raise ValueError(f"{name}: packet count changed")
    origins = []
    counts = []
    for i, (hz, count) in enumerate([(video_hz, 12), (audio_hz, 95)]):
        packets = [p for p in report["packets"] if p["stream_index"] == i]
        actual = [row[1:] for row in rows if row[0] == i]
        if (streams[i]["time_base"] != f"1/{hz}" or len(packets) != count or len(actual) != count):
            raise ValueError(f"{name}: unexpected clock or packet count in stream {i}")
        # Rust exposes physical timestamps, normalized separately per track.
        # FFmpeg can shift the track by an edit or by composition preroll.
        pts = min(p["pts"] for p in packets)
        dts = packets[0]["dts"]
        origins.extend([pts, dts])
        counts.append(count)
        for j, (row, p) in enumerate(zip(actual, packets)):
            # Both readers use the same file. Equal positions and lengths
            # select the exact same bytes without decoding or re-encoding.
            expected = [p["pts"] - pts, p["dts"] - dts, int(p["pos"]), int(p["size"]),
                        int("K" in p["flags"])]
            if row != expected:
                raise ValueError(f"{name}: packet {i}/{j}: {row} != {expected}")
    return [moofs, *(s["time_base"] for s in streams), *origins, *counts, *extra, len(rows)]


def exercise(folder, program, edits=False):
    version = run(folder, "ffmpeg", "-version").decode().split()[2]
    ffmpeg = ["ffmpeg", "-v", "error", "-xerror", "-nostdin"]
    for codec, options in ENCODERS.items():
        # Start from a populated moov so AV1 configuration is available
        # before the empty_moov remux. Keep the same coded packets throughout.
        src = f"{codec}-0.mp4"
        run(folder, *ffmpeg, "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=6",
            "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "2",
            *options, "-g", "6", "-c:a", "aac", "-movflags", LAYOUTS[0], src)
        if edits:
            for flags in LAYOUTS[:2]:
                name = f"{codec}-edit-{flags}.mp4"
                run(folder, *ffmpeg, "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=6",
                    "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "2",
                    *options, "-g", "6", "-c:a", "aac", "-movflags", flags, "-use_editlist", "1", name)
                yield [version, codec, flags, *compare(folder, name, codec, program, True)]
            continue
        for i, flags in enumerate(LAYOUTS):
            name = f"{codec}-{i}.mp4"
            if i:
                run(folder, *ffmpeg, "-i", src, "-map", "0", "-c", "copy", "-movflags", flags, name)
            yield [version, codec, flags, *compare(folder, name, codec, program)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=ROOT / "target/p141/reverse")
    parser.add_argument("--check", action="store_true", help="compare with docs/p141/reverse.csv")
    parser.add_argument("--edits", action="store_true", help="explicit edits with AAC priming")
    args = parser.parse_args()
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    program = build(work)
    with TemporaryDirectory(dir=work) as tmp:
        rows = list(exercise(Path(tmp), program, args.edits))
    output = work / ("edits.csv" if args.edits else "reverse.csv")
    with output.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        fields = FIELDS.split()
        if args.edits:
            fields[-1:-1] = ["ffprobe_default_video", "ffprobe_default_audio"]
        writer.writerow(fields)
        writer.writerows(rows)
    if args.check and output.read_bytes() != (ROOT / ("docs/p141c/edits.csv" if args.edits else "docs/p141/reverse.csv")).read_bytes():
        raise ValueError("results differ from docs/p141/reverse.csv")
    print(f"{output}: {sum(row[-1] for row in rows)} matching packets")


if __name__ == "__main__":
    main()
