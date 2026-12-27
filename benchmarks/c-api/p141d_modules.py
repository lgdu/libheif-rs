# SPDX-License-Identifier: LGPL-3.0-or-later
"""Local test with upstream v4 libheif-x265.so and libheif-aomenc.so modules."""
import argparse
import csv
import json
import os
from pathlib import Path
import subprocess
import tempfile


def decode(path, index):
    return subprocess.check_output([
        "ffmpeg", "-v", "error", "-xerror", "-ignore_editlist", "1", "-i", path,
        "-map", f"0:{index}", "-pix_fmt", "+", "-vsync", "0", "-f", "rawvideo", "-"
    ], timeout=45)


def inspect(path, codec, mode, gop, writer, flags, reference):
    probe = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-ignore_editlist", "1", "-show_entries",
        "stream=index,id,codec_name,time_base:packet=stream_index,pts", "-of", "json", path
    ], timeout=45))
    pairs = ("picture", "video") if mode == "pair" else (mode,)
    ids = [1, 4, 2, 3] if mode == "pair" else [1, 2]
    streams = [(int(s["id"], 0), s["codec_name"], s["time_base"]) for s in probe["streams"]]
    if streams != [(i, codec, "1/1000") for i in ids] or len(flags) != len(pairs):
        raise ValueError((path, streams, flags))
    for i, handler in enumerate(pairs):
        # libheif 1.23.7 reads a valid auxl reference on a video track but
        # reports heif_track_has_alpha_channel == 0. The C client checks auxl.
        if flags[i] != int(writer != "original" or handler != "video"):
            raise ValueError((path, handler, flags))
        video = handler == "video"
        expected = [0, 43, 85, 126] if video else [0, 40, 81, 123]
        times, sizes = [], []
        skew = False
        for j, length in enumerate((24576, 16384)):
            index = 2*i + j
            pts = [p["pts"] for p in probe["packets"] if p["stream_index"] == index]
            # Only upstream can have the known unequal-duration B-frame skew.
            if (writer == "original" and codec == "hevc" and gop == "unrestricted" and
                    pts == ([0, 83, 44, 126] if video else [0, 83, 39, 123])):
                skew = True
            elif sorted(pts) != expected or (gop == "intra" and pts != expected):
                raise ValueError((path, index, pts, expected))
            times.append(" ".join(map(str, pts)))
            data = decode(path, index)
            if len(data) != length:
                raise ValueError((path, index, len(data)))
            sizes.append(length)
            if writer == "original":
                reference[handler, j] = data
            elif data != reference[handler, j]:
                raise ValueError((path, handler, index, "FFmpeg pixel mismatch"))
        yield [codec, writer, mode, handler, gop, *ids[2*i:2*i+2], flags[i], *times, *sizes,
               "upstream-pts-skew" if skew else "reference" if writer == "original" else "exact"]


def exercise(args, tmp):
    loader = os.environ.get("LD_LIBRARY_PATH", "")
    modules = args.modules or args.prefix / "lib/libheif"
    client = tmp / "modules"
    subprocess.run([
        "cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", "-O2", "-fPIC",
        f"-I{args.prefix}/include", Path(__file__).with_suffix(".c"), f"-L{args.prefix}/lib",
        "-lheif", "-ldl", f"-Wl,-rpath-link,{args.prefix}/lib:{loader}", "-o", client
    ], check=True)
    libs = {"original": args.original.resolve(strict=True), "rust": args.rust.resolve(strict=True)}
    for name, library in libs.items():
        (tmp / name).mkdir()
        (tmp / name / "libheif.so.1").symlink_to(library)

    for codec, module in (("av1", "aomenc"), ("hevc", "x265")):
        plugin = (modules / f"libheif-{module}.so").resolve(strict=True)
        for gop in ("intra", "unrestricted"):
            reference = {}
            for name, modes in (("original", ("picture", "video")), ("rust", ("picture", "pair"))):
                env = dict(os.environ, LD_LIBRARY_PATH=f"{tmp / name}:{loader}")
                for mode in modes:
                    path = tmp / f"{codec}-{name}-{gop}-{mode}.mp4"
                    flags = subprocess.check_output([client, libs[name], plugin, mode, gop, path],
                                                    env=env, timeout=45, text=True).split()
                    yield from inspect(path, codec, mode, gop, name, list(map(int, flags)), reference)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ("prefix", "original", "rust", "output"):
        cli.add_argument("--" + key, type=Path, required=True)
    cli.add_argument("--modules", type=Path, help="Directory of libheif plugins (default PREFIX/lib/libheif)")
    args = cli.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        rows = list(exercise(args, Path(folder)))
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="") as out:
        table = csv.writer(out, lineterminator="\n")
        table.writerow(["codec", "writer", "mode", "handler", "gop", "color_id", "alpha_id", "has_alpha",
                        "color_pts", "alpha_pts", "color_bytes", "alpha_bytes", "result"])
        table.writerows(rows)
    print(f"External encoder modules: {len(rows)} track pairs, {sum(r[-1] == 'exact' for r in rows)} pixel matches")
