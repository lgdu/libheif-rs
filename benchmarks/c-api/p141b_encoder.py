# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay real intra packets through v4 encoder callbacks and cross-decode."""
import argparse
import csv
import os
from pathlib import Path
import re
import subprocess
import tempfile


def packets(fmt, b_frames=False):
    av1 = fmt == "avif"
    options = (["-c:v", "libaom-av1", "-cpu-used", "8", "-f", "ivf"] if av1 else
               ["-c:v", "libx265", "-x265-params", "log-level=error:pools=none:aud=1:repeat-headers=1", "-f", "hevc"])
    if b_frames:
        options[3] += ":bframes=1:b-adapt=0:scenecut=0"
    data = subprocess.check_output(["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
                                    "testsrc2=size=64x64:rate=5", "-frames:v", "4",
                                    *options, "-g", "4" if b_frames else "1", "-threads", "1", "-"], timeout=45)
    return split_packets(data, av1)


def split_packets(data, av1):
    groups = []
    if av1:
        pos = 32
        while pos < len(data):
            size = int.from_bytes(data[pos:pos + 4], "little")
            pos += 12
            groups.append([data[pos:pos + size]])
            pos += size
    else:
        for nal in re.split(b"\0\0\0?\1", data)[1:]:
            if nal[0] >> 1 == 35:
                groups.append([])
            groups[-1].append(nal)
    if len(groups) != 4:
        raise ValueError("expected four encoded pictures")
    return b"".join(bytes([len(g)]) + b"".join(len(p).to_bytes(2, 'big') + p for p in g) for g in groups)


def exercise(args, tmp):
    client = tmp / "client"
    loader = os.environ.get("LD_LIBRARY_PATH", "")
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", "-O2", "-fPIC",
                    f"-I{args.prefix}/include", Path(__file__).with_suffix(".c"), f"-L{args.prefix}/lib",
                    "-lheif", "-ldl", f"-Wl,-rpath-link,{args.prefix}/lib:{loader}", "-o", client], check=True)
    providers = {"original": args.original.resolve(strict=True), "rust": args.rust.resolve(strict=True)}
    for name, library in providers.items():
        (tmp / name).mkdir()
        (tmp / name / "libheif.so.1").symlink_to(library)

    for fmt in ("avif", "heic"):
        source = tmp / fmt
        regular = packets(fmt)
        path = tmp / f"{fmt}.mp4"

        def run(name, mode):
            env = dict(os.environ, LD_LIBRARY_PATH=f"{tmp / name}:{loader}")
            return subprocess.check_output([client, providers[name], mode, fmt, source, path],
                                           text=True, env=env, timeout=30).strip()

        expected = None
        for writer, modes in (("original", ["explicit"]), ("rust", ["explicit", "implicit", "reorder",
                                                                       "short", "error", "range", "duplicate"])):
            for mode in modes:
                path.unlink(missing_ok=True)
                source.write_bytes(packets(fmt, True) if fmt == "heic" and mode == "reorder" else regular)
                result = run(writer, mode).split(",")
                if mode in ("short", "error", "range", "duplicate"):
                    if result[-1] == "0/0" or (mode == "error" and result[-1] != "8/0") or path.exists():
                        raise ValueError((fmt, writer, mode, result))
                    yield [fmt, writer, mode, *result, "", ""]
                    continue
                if result != ["1", "4", "4", "4" if writer == "original" else "3", "1", "0/0"]:
                    raise ValueError((fmt, writer, mode, result))
                observations = [run(reader, "read") for reader in providers]
                if expected is None:
                    expected = observations[0]
                if mode == "reorder":
                    times = subprocess.check_output(["ffprobe", "-v", "error", "-show_entries", "packet=pts",
                                                     "-of", "csv=p=0", path], text=True, timeout=30)
                    if list(map(int, times.split())) != [0, 81, 40, 123]:
                        raise ValueError((fmt, times))
                    # HEVC uses a real B picture. AV1 replays independent coded
                    # frames with swapped IDs to check container-level ordering.
                    if fmt == "avif":
                        old = expected.split()
                        order = [0, 2, 1, 3]
                        new = " ".join(f"{40+i}.{old[j].split('.')[1]}" for i, j in enumerate(order))
                        if observations != [expected, new]:
                            raise ValueError((fmt, observations))
                    elif observations[0] != observations[1]:
                        raise ValueError((fmt, observations))
                elif observations != [expected, expected]:
                    raise ValueError((fmt, writer, mode, expected, observations))
                for obs in observations:
                    if [i.split(".")[0] for i in obs.split()] != ["40", "41", "42", "43"]:
                        raise ValueError((fmt, mode, obs))
                yield [fmt, writer, mode, *result, *observations]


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
        table.writerow(["format", "writer", "mode", "starts", "frames", "packets", "drains", "frees", "error",
                        "original", "rust"])
        table.writerows(rows)
