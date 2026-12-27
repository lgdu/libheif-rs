# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-check independent colour and Alpha plugins with two FFmpeg tracks."""
import argparse
import csv
import json
import os
from pathlib import Path
import subprocess
import tempfile

from p141b_encoder import split_packets


def streams(tmp, fmt, alpha, reorder=False):
    # Both planes are lossless to allow a byte-for-byte oracle even across
    # different libaom/x265, FFmpeg and CPU versions.
    av1 = fmt == "avif"
    pix = "gray" if alpha else "yuv420p"
    raw = bytearray()
    for i in range(4):
        raw.extend((x + 2*y + 16*i if alpha else 18 + (x*5 + y*9 + 20*i) % 215)
                   for y in range(64) for x in range(64))
        if not alpha:
            raw.extend([97+i]*1024 + [163-i]*1024)
    if av1:
        assert not reorder
        opts = ["-c:v", "libaom-av1", "-cpu-used", "8", "-crf", "0", "-b:v", "0", "-f", "ivf"]
    else:
        params = "log-level=error:pools=none:aud=1:repeat-headers=1:lossless=1"
        if reorder:
            params += ":bframes=1:b-adapt=0:scenecut=0"
        opts = ["-c:v", "libx265", "-x265-params", params, "-f", "hevc"]
    encoded = subprocess.check_output([
        "ffmpeg", "-v", "error", "-f", "rawvideo", "-s", "64x64", "-pix_fmt", pix,
        "-r", "5", "-color_range", "pc", "-i", "-", "-frames:v", "4", "-color_range", "pc", *opts,
        "-g", "4" if reorder else "1", "-threads", "1", "-"
    ], input=raw, timeout=45)
    name = f"{fmt}-{'mask' if alpha else 'color'}" + ("-b" if reorder else "")
    (tmp / name).write_bytes(split_packets(encoded, av1))
    return tmp / name, bytes(raw)


def check_ffmpeg(file, fmt, writer, mode, raw):
    # A physical pass without edit-list repetition. Read each plane from
    # its own unmodified track, bypassing automatic range/pixel conversion.
    entries = "stream=index,codec_name,time_base:packet=stream_index,pts"
    probe = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-ignore_editlist", "1", "-show_entries", entries,
        "-of", "json", file
    ], timeout=45))
    codec = "av1" if fmt == "avif" else "hevc"
    if [(s["index"], s["codec_name"], s["time_base"]) for s in probe["streams"]] != [
            (0, codec, "1/1000"), (1, codec, "1/1000")]:
        raise ValueError((fmt, writer, mode, probe))
    cfr = mode.endswith("-cfr")
    skew = writer == "original" and mode.endswith("-b")
    timestamps = []
    for i, lane in enumerate(("color", "alpha")):
        pts = [p["pts"] for p in probe["packets"] if p["stream_index"] == i]
        expected = [0, 40, 80, 120] if cfr else [0, 40, 81, 123]
        if mode.startswith(lane + "-b"):
            expected[1], expected[2] = expected[2], expected[1]
            if skew:
                # libheif 1.23.7 assigns incorrect composition offsets when
                # the reordered pictures have unequal durations. Track this
                # explicitly, without requiring Rust to recreate the drift.
                expected = [0, 83, 39, 123]
        if pts != expected:
            raise ValueError((fmt, writer, mode, lane, pts, expected))
        timestamps.append(" ".join(map(str, pts)))
        pixels = subprocess.check_output([
            "ffmpeg", "-v", "error", "-xerror", "-ignore_editlist", "1", "-i", file,
            "-map", f"0:{i}", "-pix_fmt", "+", "-vsync", "0", "-f", "rawvideo", "-"
        ], timeout=45)
        if pixels != raw[i]:
            raise ValueError((fmt, writer, mode, lane, "FFmpeg pixel mismatch", len(pixels)))
    return timestamps, skew


def check_decoder(run, file, fmt, mode):
    # Hold six samples on just one lane, spanning the four-frame loop.
    # The plugin also checks each alpha ID against the returned luma ID.
    rows = [run(lib, "p141b_plugin", mode, file).decode().strip().split(",")
            for lib in ("original", "rust")]
    base = 160 if fmt == "avif" else 40
    failed = mode == "alpha-error"
    samples = [0, 1] if failed else [0, 1, 2, 3] * 2
    timeline = " ".join(f"{base+i}.{40+i}.-" for i in samples)
    calls = ["2", "7/0", "2", "11", "15", "1", "2"] if failed else ["8", "13/0", "2", "16", "31", "1", "2"]
    # Compare the compressed packet hash across readers, not across CPUs.
    if (rows[0] != rows[1] or len(rows[0]) != 9 or rows[0][0].strip() != timeline
            or rows[0][1:8] != calls):
        raise ValueError((fmt, mode, rows))


def exercise(args, tmp):
    loader = os.environ.get("LD_LIBRARY_PATH", "")
    for fixture in ("p141d_alpha", "p141b_plugin"):
        subprocess.run([
            "cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", "-O2", "-fPIC",
            f"-I{args.prefix}/include", Path(__file__).with_name(fixture + ".c"), f"-L{args.prefix}/lib",
            "-lheif", "-ldl", f"-Wl,-rpath-link,{args.prefix}/lib:{loader}", "-o", tmp / fixture
        ], check=True)
    libs = {"original": args.original.resolve(strict=True), "rust": args.rust.resolve(strict=True)}
    for name, library in libs.items():
        (tmp / name).mkdir()
        (tmp / name / "libheif.so.1").symlink_to(library)

    def run(name, fixture, *params):
        env = dict(os.environ, LD_LIBRARY_PATH=f"{tmp / name}:{loader}")
        return subprocess.check_output([tmp / fixture, libs[name], *params], env=env, timeout=45)

    errors = {"alpha-error": "8/0", "color-error": "8/0", "alpha-start-error": "8/0", "alpha-frame-error": "8/0",
              "alpha-short": "5/2006", "alpha-duplicate": "5/2006"}
    for fmt in ("avif", "heic"):
        color, yuv = streams(tmp, fmt, False)
        alpha, mask = streams(tmp, fmt, True)
        expected = b"".join(yuv[i*6144:(i+1)*6144] + mask[i*4096:(i+1)*4096] for i in range(4)) * 2
        modes = ["alpha-late", "color-late"]
        if fmt == "heic":
            color_b, _ = streams(tmp, fmt, False, True)
            alpha_b, _ = streams(tmp, fmt, True, True)
            modes.extend(["color-b-cfr", "alpha-b-cfr", "color-b", "alpha-b"])
        for writer in libs:
            for mode in modes + (["implicit", *errors] if writer == "rust" else []):
                path = tmp / f"{fmt}-{writer}-{mode}.mp4"
                params = [fmt, color_b if mode.startswith("color-b") else color,
                          alpha_b if mode.startswith("alpha-b") else alpha, path]
                row = run(writer, "p141d_alpha", mode, *params).decode().strip().split(",")
                context = [fmt, writer, mode, *row]
                if len(row) != 8 or row[-2:] != ["2", errors.get(mode, "0/0")]:
                    raise ValueError(context)
                if mode in errors:
                    if path.exists():
                        raise ValueError(context)
                    yield [*context, "", "", 0, 0, 0, 0, "rejected"]
                    continue
                delays = [0 if mode == "alpha-late" else 2, 0 if mode == "color-late" else 3]
                for i, delay in enumerate(delays):
                    observed = list(map(int, row[3*i:3*i+3]))
                    if (observed[:2] != [delay, 4] or observed[2] < delay + 1 or
                            (writer == "rust" and observed[2] != delay + 1)):
                        raise ValueError(context)
                pts, skew = check_ffmpeg(path, fmt, writer, mode, (yuv, mask))
                if skew:
                    yield [*context, *pts, 4, 0, 0, 0, "upstream-pts-skew"]
                    continue
                for reader in libs:
                    read = "read-cfr" if mode.endswith("-cfr") else "read"
                    actual = run(reader, "p141d_alpha", read, *params)
                    if actual != expected:
                        raise ValueError((context, reader, "YUV or Alpha mismatch", len(actual)))
                checks = []
                if mode.endswith("-late"):
                    checks.append(mode)
                    if mode == "alpha-late":
                        checks.append("alpha-error")
                for delay_mode in checks:
                    check_decoder(run, path, fmt, delay_mode)
                yield [*context, *pts, 4, 8, 8, len(checks), "exact"]


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ("prefix", "original", "rust", "output"):
        cli.add_argument("--" + key, type=Path, required=True)
    args = cli.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        rows = list(exercise(args, Path(folder)))
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with args.output.open("w", newline="") as out:
        table = csv.writer(out, lineterminator="\n")
        table.writerow(["format", "writer", "mode", "color_delay", "color_packets", "color_drains",
                        "alpha_delay", "alpha_packets", "alpha_drains", "frees", "error", "color_pts", "alpha_pts",
                        "ffmpeg_frame_pairs", "original_frames", "rust_frames", "plugin_comparisons", "result"])
        table.writerows(rows)
    print(f"Independent Alpha: {len(rows)} cases, {sum(r[-2] for r in rows)} delayed decoder comparisons")
