#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check sync-aligned Rust fragments in separate FFmpeg decoder processes.

Run python3 benchmarks/sequence/p141/independent.py with FFmpeg, ffprobe,
libx265, libaom and the Rust toolchain. Inputs are generated in a tempdir.
"""
import argparse
import csv
import json
import os
import re
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from reverse import ROOT, run

FIELDS = ("ffmpeg codec gop target_ms source_keys b_frames moofs starts "
          "matching_packet_pts_dts_sync complete_frames independent_frames "
          "matching_interior_seeks")
FFMPEG = ("ffmpeg", "-v", "error", "-xerror", "-nostdin")
FRAMES = 30
FPS = 12
FRAME_BYTES = 128 * 96 * 3 // 2
TARGET_MS = 250
X265 = ("-c:v", "libx265", "-tag:v", "hvc1", "-preset", "superfast", "-x265-params")
PARAMS = ("pools=none:frame-threads=1:bframes=3:b-adapt=0:scenecut=0:"
          "keyint=8:min-keyint=8:log-level=error:open-gop=")
CASES = [
    ("hevc", "closed", (*X265, PARAMS + "0")),
    ("hevc", "open", (*X265, PARAMS + "1")),
    ("av1", "variable", ("-c:v", "libaom-av1", "-cpu-used", "8", "-threads", "1",
                         "-g", "99", "-force_key_frames", "expr:eq(n,0)+eq(n,5)+eq(n,14)+eq(n,21)")),
]


def build(work, source=Path(__file__).resolve().with_suffix(".rs")):
    target = os.environ.get("CARGO_TARGET_DIR", work / "build")
    lines = run(ROOT, "cargo", "build", "--locked", "--offline", "-p", "heif-core",
                "--target-dir", target, "--message-format=json-render-diagnostics",
                CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="0")
    lib, = [Path(path) for record in map(json.loads, lines.splitlines())
            if record["reason"] == "compiler-artifact" and record["target"]["name"] == "heif_core"
            for path in record["filenames"] if path.endswith(".rlib")]
    program = work / f"{source.stem}-probe"
    run(ROOT, "rustc", "--edition=2024", source,
        "-L", f"dependency={lib.parent}", "--extern", f"heif_core={lib}", "-o", program)
    return program


def packets(folder, name):
    rows = json.loads(run(folder, "ffprobe", "-v", "error", "-of", "json", "-show_entries",
                          "packet=pts,dts,flags", name))["packets"]
    return [(p["pts"], p["dts"], "K" in p["flags"]) for p in rows]


def decode(folder, name, seek=None):
    before, after = (), ()
    if seek is not None:
        before = ("-ss", f"{seek / FPS:.9f}")
        after = ("-frames:v", "1")
    return run(folder, *FFMPEG, "-threads", "1", *before, "-i", name, *after,
               "-fps_mode", "passthrough", "-c:v", "rawvideo", "-threads:v", "1",
               "-pix_fmt", "yuv420p", "-f", "rawvideo", "-")


def exercise(folder, program, version, codec, gop, options):
    run(folder, *FFMPEG, "-f", "lavfi", "-i", f"testsrc2=size=128x96:rate={FPS}",
        "-frames:v", str(FRAMES), *options, "source.mp4")
    src = packets(folder, "source.mp4")
    keys = [i for i, (_, _, key) in enumerate(src) if key]
    frames = run(folder, "ffprobe", "-v", "error", "-of", "csv=p=0",
                 "-show_entries", "frame=pict_type", "source.mp4").splitlines()
    frames = [line[:1] for line in frames if line[:1] in (b"I", b"P", b"B")]
    if len(frames) != FRAMES:
        raise ValueError(f"{gop}: missing picture types")
    b_frames = frames.count(b"B")
    original = decode(folder, "source.mp4")
    if len(original) != FRAMES * FRAME_BYTES or len(src) != FRAMES or len(keys) < 3:
        raise ValueError(f"{gop}: expected {FRAMES} frames and multiple key frames")
    if gop == "cra":
        # Identify actual first-slice NAL units, independently of sync flags.
        data = (folder / "source.mp4").read_bytes()
        ranges = json.loads(run(folder, "ffprobe", "-v", "error", "-of", "json",
                                "-show_entries", "packet=pos", "source.mp4"))["packets"]
        types = [data[int(ranges[i]["pos"]) + 4] >> 1 for i in keys]
        if b_frames or types[1:] != [21] * (len(keys) - 1):
            raise ValueError(f"missing CRA sequence: {types}")
    elif codec == "hevc" and not b_frames:
        raise ValueError(f"{gop}: no B frames")
    cuts = list(map(int, run(folder, program, str(TARGET_MS)).splitlines()))
    if gop == "open":
        # The later sync flags describe CRAs with leading pictures.
        expected = [0]
    else:
        expected = [0]
        for frame in keys[1:]:
            if (frame - expected[-1]) * 1000 >= TARGET_MS * FPS:
                expected.append(frame)
        if gop == "variable" and len({b - a for a, b in zip(expected, expected[1:])}) < 2:
            raise ValueError("missing variable GOP intervals")
    if cuts != expected:
        raise ValueError(f"{gop}: unexpected cuts {cuts} != {expected}")
    if packets(folder, "complete.mp4") != src or decode(folder, "complete.mp4") != original:
        raise ValueError(f"{gop}: whole movie differs")
    seeks = 0
    for i, (start, end) in enumerate(zip(cuts, cuts[1:] + [FRAMES])):
        unit = f"unit-{i}.mp4"
        # A fresh demuxer sees no preceding mdat or decoder state. Compare
        # the original packet clocks as well as every decoded Y, U and V byte.
        if packets(folder, unit) != src[start:end]:
            raise ValueError(f"{gop}: unit {i} packet timestamps or sync differ")
        if decode(folder, unit) != original[start * FRAME_BYTES:end * FRAME_BYTES]:
            raise ValueError(f"{gop}: unit {i} pixels differ")
        if end - start > 1:
            # Seeking into a fragment must decode the necessary preroll.
            target = next((j for j in range(start + 1, end) if frames[j] != b"I"), None)
            if target is None:
                raise ValueError(f"{gop}: no inter picture in unit {i}")
            frame = decode(folder, "complete.mp4", target)
            if frame != original[target * FRAME_BYTES:(target + 1) * FRAME_BYTES]:
                raise ValueError(f"{gop}: seek to frame {target} differs")
            seeks += 1
    return [version, codec, gop, TARGET_MS, len(keys), b_frames, len(cuts),
            " ".join(map(str, cuts)), len(src), FRAMES, FRAMES, seeks]


CLIENT_FIELDS = ("ffmpeg codec gop packets raw_bytes raw_checksum raw_end "
                 "direct_fragment_end matching_yuv_frames yuv_end ffmpeg_frames")


def ordinary(client, folder, program, version, codec, gop, options):
    # The upstream sequence C client expects 64x64 4:2:0 in YUV mode.
    run(folder, *FFMPEG, "-f", "lavfi", "-i", f"testsrc2=size=64x64:rate={FPS}",
        "-frames:v", str(FRAMES), *options, "source.mp4")
    run(folder, program, str(TARGET_MS), "export")

    def read(name, mode):
        result = subprocess.run([client, name, mode], cwd=folder, capture_output=True,
                                check=True, timeout=90)
        # libde265 can print plugin warnings before the client summary.
        status = result.stderr.decode().strip().splitlines()[-1]
        return dict(re.findall(r"(\w+)=(\S+)", status)), result.stdout

    raw, _ = read("source.mp4", "raw")
    direct, _ = read("complete.mp4", "raw")
    if raw["count"] != str(FRAMES) or raw["end"] != "13/0" or direct["end"] != "2/0":
        raise ValueError(f"{gop}: unexpected original parser behavior")
    if read("export.mp4", "raw") != (raw, b""):
        raise ValueError(f"{gop}: packet transcript differs after ordinary export")
    expected, pixels = read("source.mp4", "yuv")
    count = int(expected["count"])
    if count <= 0 or len(pixels) != count * 64 * 64 * 3 // 2:
        raise ValueError(f"{gop}: no valid upstream pixels")
    if read("export.mp4", "yuv") != (expected, pixels):
        raise ValueError(f"{gop}: original source/export output differs")
    full = decode(folder, "source.mp4")
    if len(full) != FRAMES * 64 * 64 * 3 // 2 or decode(folder, "export.mp4") != full:
        raise ValueError(f"{gop}: FFmpeg source/export output differs")
    return [version, codec, gop, FRAMES, raw["bytes"], raw["checksum"], raw["end"],
            direct["end"], count, expected["end"], FRAMES]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", type=Path, help="run ordinary export checks using the original libheif C client")
    parser.add_argument("--cra", action="store_true", help="also test open GOP without leading pictures")
    parser.add_argument("--work", type=Path, default=ROOT / "target/p141c")
    parser.add_argument("--check", type=Path, help="compare the resulting CSV with this file")
    args = parser.parse_args()
    work = args.work.resolve() / "independent"
    work.mkdir(parents=True, exist_ok=True)
    program = build(work)
    version = run(work, "ffmpeg", "-version").decode().split()[2]
    rows = []
    cases = list(CASES)
    if args.cra:
        cases.append(("hevc", "cra", (*X265, PARAMS.replace("bframes=3", "bframes=0") + "1")))
    check = ordinary if args.client else exercise
    prefix = [args.client.resolve()] if args.client else []
    for case in cases:
        with TemporaryDirectory(dir=work) as tmp:
            rows.append(check(*prefix, Path(tmp), program, version, *case))
    output = work.parent / ("ordinary.csv" if args.client else "independent.csv")
    with output.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow((CLIENT_FIELDS if args.client else FIELDS).split())
        writer.writerows(rows)
    if args.check and output.read_bytes() != args.check.read_bytes():
        raise ValueError(f"results differ from {args.check}")
    if args.client:
        print(f"{output}: {sum(row[-3] for row in rows)} matching original source/export frames")
    else:
        print(f"{output}: {sum(row[-2] for row in rows)} matching independent frames")


if __name__ == "__main__":
    main()
