#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay the desktop C sequence client on Linux with matched encoder libraries."""

from argparse import ArgumentParser
import csv
from ctypes import CDLL, c_char_p
from hashlib import sha256
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

SOURCE = Path(__file__).resolve().parents[2] / "sequence.c"


def call(command, directory, env=None):
    return subprocess.run(command, cwd=directory, env=env, check=True, stdout=subprocess.PIPE, timeout=90).stdout


def client(directory, include, mode):
    # The first binary is the ordinary client, with plane capture enabled.
    # The other two change one input to the upstream encoder only.
    src = SOURCE
    if mode != "default":
        text = src.read_text()
        if mode == "clock":
            edits = [("timescale(c,1000)", "timescale(c,40)"), ("timescale(t,1000)", "timescale(t,40)"),
                     ("duration(img,40+i)", "duration(img,1000)"), ("duration(s,40+i)", "duration(s,1000)")]
        else:
            setup = "heif_context_set_sequence_timescale(c,1000);"
            edits = [(setup, setup + '\n    OK(heif_encoder_set_parameter_string(enc,"tune","ssim"));')]
        for old, new in edits:
            if text.count(old) != 1:
                raise ValueError(f"review sequence client change: {old}")
            text = text.replace(old, new)
        src = directory / (mode + ".c")
        src.write_text(text)
    call(["cc", "-std=c11", "-O2", "-DHEIF_NATIVE_TRACE=1", "-Wno-deprecated-declarations",
          "-I", SOURCE.parent, "-I", include, src, "-L", directory, "-lheif", "-ldl", "-o", directory / mode],
         directory)


def linked(provider, env, directory):
    libraries = {}
    for line in call(["ldd", provider], directory, env).decode().splitlines():
        match = re.match(r"\s*lib(aom|x265)\.so\.\d+ => (.+?) \(0x", line)
        if match:
            libraries[match[1]] = Path(match[2]).resolve(strict=True)
    if libraries.keys() != {"aom", "x265"}:
        raise ValueError(f"need both linked encoders for {provider}")
    return libraries


def vui(path):
    log = subprocess.run(["ffmpeg", "-nostdin", "-hide_banner", "-i", path, "-map", "0:v:0", "-c", "copy",
                          "-bsf:v", "trace_headers", "-f", "null", "-"], timeout=30, check=True,
                         stderr=subprocess.PIPE, text=True).stderr

    def field(key):
        value, = set(re.findall(r"\bvui_" + key + r"\s+[01]+ = (\d+)", log))
        return value

    return field("time_scale") + "/" + field("num_units_in_tick")


def replay(work, original, rust, deps, previous):
    readers = {"upstream": original, "rust": rust}
    providers = dict(readers)
    if previous:
        providers["prior-preset"] = previous
    libs, environments = {}, {}
    for name, folder in providers.items():
        libs[name] = folder / "libheif.so.1"
        path = [str(folder), str(deps), os.environ.get("LD_LIBRARY_PATH", "")]
        env = dict(os.environ, HEIF_TEST_INTRA="1", LIBHEIF_PLUGIN_PATH=str(work / "empty"),
                   LD_LIBRARY_PATH=os.pathsep.join(filter(None, path)))
        env.pop("HEIF_TEST_CAP", None)
        environments[name] = env
    if len({file.resolve(strict=True) for file in libs.values()}) != len(libs):
        raise ValueError("provide distinct libheif builds")
    enc = [linked(lib, environments[name], work) for name, lib in libs.items()]
    if any(v != enc[0] for v in enc[1:]):
        raise ValueError(f"mismatched encoder libraries: {enc}")
    version = CDLL(str(enc[0]["aom"])).aom_codec_version()
    aom = ".".join(str(version >> n & 255) for n in (16, 8, 0))
    x265 = c_char_p.in_dll(CDLL(str(enc[0]["x265"])), "x265_version_str").value.decode()
    for codec, fmt, control in (("heic", "1", "clock"), ("avif", "4", "ssim")):
        settings = [(name, "default") for name in providers] + [("upstream", control)]
        for writer, mode in settings:
            path = work / f"{writer}-{mode}.{codec}"
            call([work / mode, libs[writer], "write", path, fmt], work, environments[writer])
            results = []
            for reader in readers:
                (work / "planes.bin").unlink(missing_ok=True)
                trace = call([work / "default", libs[reader], "read", path, "8"], work, environments[reader])
                pixels = (work / "planes.bin").read_bytes()
                results.append((trace, pixels))
            frames = trace.count(b"frame ")
            if results[0] != results[1] or frames != 6 or len(pixels) != 6 * 64 * 64 * 3 // 2:
                raise ValueError((codec, writer, mode, "readback mismatch"))
            rate = vui(path) if fmt == "1" else "-"
            yield aom, x265, codec, writer, mode, frames, len(pixels), rate, sha256(pixels).hexdigest()


def main():
    cli = ArgumentParser(description=__doc__)
    cli.add_argument("--include", type=Path, required=True, help="original 1.23.7 SDK include directory")
    cli.add_argument("--pair", type=Path, nargs=3, metavar=("ORIGINAL", "RUST", "CODECS"),
                     action="append", required=True, help="library directories for one matched pair")
    cli.add_argument("--previous", type=Path, help="optional prior-preset control for the last pair")
    cli.add_argument("--output", type=Path, required=True)
    args = cli.parse_args()
    rows = []
    with TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        (work / "empty").mkdir()
        (work / "libheif.so").symlink_to((args.pair[0][0] / "libheif.so.1").resolve(strict=True))
        for mode in ("default", "clock", "ssim"):
            client(work, args.include.resolve(), mode)
        for index, group in enumerate(args.pair):
            prior = args.previous.resolve() if args.previous and index == len(args.pair) - 1 else None
            rows.extend(replay(work, *(f.resolve(strict=True) for f in group), prior))
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow("aom x265 codec writer mode frames bytes vui pixels_sha256".split())
        writer.writerows(rows)
    print(len(rows), "encoder controls read by both providers")


if __name__ == "__main__":
    main()
