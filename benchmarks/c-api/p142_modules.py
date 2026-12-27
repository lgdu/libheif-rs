#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Test standalone module installation and frame-by-frame SDL output."""
import argparse
import csv
import hashlib
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile

from package_cli import png, require


MODULES = {
    "JPEG_DECODER": ("jpegdec", "jpeg"),
    "JPEG_ENCODER": ("jpegenc", "jpeg"),
    "OpenJPEG_DECODER": ("j2kdec", "openjpeg"),
    "OpenJPEG_ENCODER": ("j2kenc", "openjpeg"),
    "FFMPEG_DECODER": ("ffmpegdec", "ffmpeg"),
    "X264": ("x264", "x264"),
    "OpenH264_DECODER": ("openh264dec", "openh264"),
    "RAV1E": ("rav1e", "rav1e"),
    "SvtEnc": ("svtenc", "svt"),
    "KVAZAAR": ("kvazaar", "kvazaar"),
    "OPENJPH_ENCODER": ("jphenc", "openjph"),
    "VVENC": ("vvenc", "vvenc"),
    "VVDEC": ("vvdec", "vvdec"),
    "UVG266": ("uvg266", "uvg266"),
}


def install(args, work):
    build = work / "build"
    stage = work / "stage"
    options = [f"-DWITH_{key}_PLUGIN=ON" for key in MODULES]
    env = dict(os.environ, PKG_CONFIG_PATH=f"{args.prefix}/lib/pkgconfig:" + os.getenv("PKG_CONFIG_PATH", ""))
    subprocess.run(["cmake", "-S", Path(__file__).resolve().parents[2], "-B", build,
                    "-DLIBHEIF_PLUGINS_ONLY=ON", f"-DLIBHEIF_SOURCE={args.source}",
                    f"-DCMAKE_INSTALL_PREFIX={stage}", "-DCMAKE_INSTALL_LIBDIR=lib",
                    "-DPLUGIN_INSTALL_DIRECTORY=lib/external", *options], check=True, env=env)
    subprocess.run(["cmake", "--build", build, "--parallel", str(args.jobs)], check=True, env=env)
    subprocess.run(["cmake", "--install", build], check=True)
    modules = stage / "lib/external"
    expected = {modules / f"libheif-{name}.so" for name, _ in MODULES.values()}
    require({p for p in stage.rglob("*") if p.is_file()} == expected, "unexpected installed files")
    return modules


def viewer(args, work):
    exe = work / "heif-view"
    flags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "--libs", "sdl2"], text=True))
    sources = [args.source / "examples" / (name + ".cc") for name in ("heif_view", "sdl", "common")]
    subprocess.run([os.getenv("CXX", "c++"), "-std=c++20", "-DHAVE_BIT", "-DHAVE_UNISTD_H",
                    "-DHAVE_GETTIMEOFDAY=1", "-DWITH_UNCOMPRESSED_CODEC=1", f"-I{args.source}/libheif",
                    f"-I{args.prefix}/include", f"-I{args.source}/libheif/api", *sources, Path(__file__).with_name("p142_sdl.cc"),
                    "-Wl,--wrap=SDL_RenderPresent", f"-L{args.prefix}/lib", "-lheif", *flags, "-o", exe],
                   check=True)
    return exe


def panel(args, work):
    modules = install(args, work)
    player = viewer(args, work)
    enc, dec = (args.prefix / "bin" / cmd for cmd in ("heif-enc", "heif-dec"))
    libraries = {"original": args.original, "rust": args.rust}
    require(not args.original.samefile(args.rust), "identical providers")
    rows = []

    def run(label, *cmd, plugins=modules):
        env = dict(os.environ, LD_BIND_NOW="1", SDL_VIDEODRIVER="dummy", SDL_RENDER_DRIVER="software",
                   LC_ALL="C", LIBHEIF_PLUGIN_PATH=str(plugins),
                   LD_LIBRARY_PATH=f"{libraries[label].parent}:" + os.getenv("LD_LIBRARY_PATH", ""))
        proc = subprocess.run(cmd, cwd=work, env=env, timeout=45, capture_output=True)
        require(proc.returncode == 0, (label, cmd, proc.returncode, proc.stderr[-500:]))
        return proc.stdout

    for label, lib in libraries.items():
        for exe in (enc, dec, player, args.prefix / "bin/heif-view"):
            links = run(label, "ldd", exe).decode()
            path = re.search(r"libheif.so.1 => (\S+)", links)
            require(path and lib.samefile(path.group(1)), (label, exe))
    # Verify each module by itself, then check that co-installing other
    # backends does not hide any descriptor. Priorities can tie.
    empty = work / "empty"
    empty.mkdir()
    for key, (name, codec) in MODULES.items():
        directory = work / name
        directory.mkdir()
        filename = f"libheif-{name}.so"
        (directory / filename).symlink_to(modules / filename)
        cmd = (dec, "--list-decoders") if key.endswith("_DECODER") or key == "VVDEC" else (enc, "--list-encoders")

        def records(label, path):
            return sorted(line.removesuffix(" [default]") for line in run(label, *cmd, plugins=path).decode().splitlines()
                          if line.startswith(f"- {codec} = "))

        versions = []
        for label in libraries:
            require(not records(label, empty), (name, "unexpected built-in descriptor"))
            one = records(label, directory)
            require(one and one == records(label, modules), (name, label, one))
            versions.append(one)
        require(versions[0] == versions[1], name)
        rows.append(("module", key, "isolated+combined", "", len(versions[0]), versions[0][0]))

    for i in range(3):
        (work / f"frame{i + 1}.png").write_bytes(png(8, i * 45))
    for ext, backend in (("avif", "dav1d"), ("heic", "libde265")):
        for writer in libraries:
            filename = f"{writer}.{ext}"
            run(writer, enc, "-S", "--fps", "25", "--repetitions", "2", "--max-frames", "3",
                "-o", filename, "frame1.png")
            for timeline, count in (("loop", 6), ("raw", 3)):
                opts = ["--speedup", "100", "--show-frame-duration", "--show-track-metadata", "-d", backend]
                if timeline == "raw":
                    opts.append("--ignore-editlist")
                rendered = []
                for reader in libraries:
                    reference = run(reader, args.prefix / "bin/heif-view", *opts, filename)
                    rgb = work / "frames.rgb"
                    rgb.unlink(missing_ok=True)
                    actual = run(reader, player, *opts, filename)
                    require(reference == actual and actual.count(b"sample duration 3600 = 40 ms") == count,
                            (reader, filename, timeline, actual))
                    pixels = rgb.read_bytes()
                    size = 96 * 64 * 3
                    require(len(pixels) == size * count, (filename, len(pixels)))
                    frames = [pixels[i:i + size] for i in range(0, len(pixels), size)]
                    require(len(set(frames[:3])) == 3 and (count == 3 or frames[:3] == frames[3:]), filename)
                    rendered.append((actual, pixels))
                require(rendered[0] == rendered[1], (filename, timeline, "SDL mismatch"))
                rows.append(("SDL", ext, timeline, writer, count, hashlib.sha256(rendered[0][1]).hexdigest()))
    if args.save_plugins:
        shutil.copytree(modules, args.save_plugins)
    with args.output.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow("test backend mode writer matches version_or_rgb_sha256".split())
        writer.writerows(rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("prefix", "original", "rust", "source", "output"):
        parser.add_argument("--" + key, type=lambda p: Path(p).absolute(), required=True)
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--save-plugins", type=Path, help="save a copy in a new directory for conditional tests")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        panel(options, Path(directory))
