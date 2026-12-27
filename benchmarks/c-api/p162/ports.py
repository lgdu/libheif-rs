#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build one Rust client, run each named test once per installed .so.1."""
import argparse
import csv
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from fixture import generate

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "tools/compatibility"))
from catalog import VERSION, source_files

PROVIDERS = ("original", "rust")
ENCODERS = ("x264", "x265", "kvazaar", "uvg266", "vvenc", "aom", "rav1e", "svt")
VERIFY_MUX = {"x264": "h264", "rav1e": "av1"}
MIXED = "sequence::sequence_mixed_frame_size_70_restore"
ABI_HEADERS = "heif items properties regions sequences tai_timestamps text uncompressed plugin"


def build(a):
    tests = a.source / "tests"
    # Fixture source is taken only from the trusted release that the matrix pins.
    canonical = source_files(a.archive)
    for name, text in canonical.items():
        if name.startswith("tests/") and name.endswith((".cc", ".h")) and (a.source / name).read_text() != text:
            raise ValueError(f"Changed fixture source: {name}")
    headers = a.work / "api.h"
    headers.write_text("".join(f"#include <libheif/{'heif_' if name != 'heif' else ''}{name}.h>\n"
                               for name in ABI_HEADERS.split()))
    ffi = a.work / "api.rs"
    include = "-I" + str(a.prefix / "include")
    builtin = subprocess.check_output([os.getenv("CC", "cc"), "-print-file-name=include"], text=True).strip()
    subprocess.run(["bindgen", "--no-layout-tests", "--no-prepend-enum-name", "--no-doc-comments",
                    "--allowlist-item", "heif_.*", "--with-derive-default", headers, "-o", ffi,
                    "--", include, "-I" + builtin], check=True)
    generate(tests, a.work / "builders.inc")
    obj = a.work / "fixture.o"
    subprocess.run([os.getenv("CXX", "c++"), "-std=c++20", "-O0", "-g0", include, f"-I{tests}",
                    f"-I{a.source}/libheif/api", f"-I{a.source}/libheif", f"-I{a.source}",
                    f"-I{a.work}", "-c", HERE / "lib.cc", "-o", obj], check=True)
    exe = a.work / "ports"
    subprocess.run(["rustc", "--edition=2021", "--test", "-Dwarnings", HERE / "main.rs",
                    "-o", exe, "-L", a.prefix / "lib",
                    *[f"-Clink-arg={x}" for x in (obj, a.heifio, "-ltiff", "-lpng", "-lz", "-lstdc++", "-lheif")]],
                   check=True, env=dict(os.environ, P162_BINDINGS=str(ffi)))
    return exe


def environment(a, name, exe):
    lib = getattr(a, name)
    directory = a.work / name
    directory.mkdir()
    (directory / "libheif.so.1").symlink_to(lib)
    env = dict(os.environ, LD_BIND_NOW="1", LD_LIBRARY_PATH=f"{directory}:" + os.getenv("LD_LIBRARY_PATH", ""),
               LIBHEIF_TESTS=str(a.source / "tests"), LIBHEIF_PLUGIN_PATH=str(a.work / "empty"),
               P162_MODULES=str(a.modules))
    for key in ("P162_ENCODER", "P162_CHECK_MUX", "LD_PRELOAD"):
        env.pop(key, None)
    linked = subprocess.check_output(["ldd", exe], env=env, text=True)
    (directory / "dependencies.txt").write_text(linked)
    matches = re.findall(r"libheif\.so\.1 => (.+?) \(0x", linked)
    if len(matches) != 1 or not Path(matches[0]).samefile(lib) or "not found" in linked:
        raise RuntimeError(f"Verify {name} library resolution in {directory}")
    return env


def inventory(exe, env):
    with (ROOT / "docs/p15/cases.csv").open() as f:
        public = {(r["suite"], r["source"]): r["case"] for r in csv.DictReader(f)}
    tests = subprocess.check_output([exe, "--list"], env=env, text=True)
    cases = {}
    for test in re.findall(r"^(.+): test$", tests, re.M):
        unit, suite, line = re.fullmatch(r"(\w+)::(\w+)_(\d+)_[a-z]\w*", test).groups()
        source = f"tests/{suite}.cc#L{line}"
        case = public.pop((suite, source))
        api = {"pngdecode": "heifio", "tiffdecode": "heifio", "exif_ifd_loop": "heifio",
               "cxx_wrapper": "C++"}.get(suite, "C")
        scope = "modules" if suite == "derived_images_shared_input_threads" else "default"
        path = str((HERE / f"{unit}.rs").relative_to(ROOT))
        cases[test] = [suite, source, case, path, test, api, scope]
    if len(cases) != 142 or MIXED not in cases:
        raise ValueError(f"Invalid test inventory: {len(cases)}")
    return cases


def verify_mux(path, encoder):
    # Stronger than the original restore-after-rejection test. Complete the
    # container and decode both frames with an unrelated demuxer and decoder.
    output = path / "out.heif"
    probe = subprocess.check_output(
        ["ffprobe", "-v", "error", "-show_entries", "stream=codec_name,width,height,nb_frames",
         "-show_entries", "packet=duration,flags", "-of", "json", output], timeout=60)
    (path / "probe.json").write_bytes(probe)
    data = json.loads(probe)
    stream, = data["streams"]
    if ((stream["codec_name"], stream["width"], stream["height"], int(stream["nb_frames"]))
            != (VERIFY_MUX[encoder], 128, 64, 2)
            or [int(p["duration"]) for p in data["packets"]] != [1000, 1000]
            or "K" not in data["packets"][0]["flags"]):
        raise ValueError(f"Unexpected frame or packet metadata in {output}")
    pixels = subprocess.check_output(
        ["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-threads", "1", "-i", output,
         "-fps_mode", "passthrough", "-pix_fmt", "yuv420p", "-f", "rawvideo", "-"], timeout=60)
    if pixels != bytes([128]) * (2 * 128 * 64 * 3 // 2):
        raise ValueError(f"Wrong decoded size or pixels in {output}")


def run(a):
    if a.rust.samefile(a.original) or not any(a.modules.glob("*.so")):
        raise ValueError("Use distinct providers and a populated trusted plugin directory")
    a.work.mkdir(parents=True, exist_ok=False)
    (a.work / "empty").mkdir()
    exe = build(a)
    envs = {p: environment(a, p, exe) for p in PROVIDERS}
    cases = inventory(exe, envs["rust"])
    jobs = [(k, None) for k in cases] + [(MIXED, x) for x in ENCODERS]

    def single(job):
        provider, (test, encoder) = job
        path = a.work / provider / (test if not encoder else f"mixed-{encoder}")
        path.mkdir()
        env = envs[provider].copy()
        if encoder:
            env["P162_ENCODER"] = encoder
            if encoder in VERIFY_MUX:
                env["P162_CHECK_MUX"] = "1"
        # Each test gets its own output directory, C global state and deadline.
        # The mock sequence plugin cannot affect other registrations.
        try:
            proc = subprocess.run([exe, test, "--exact", "--test-threads=1", "--nocapture"],
                                  capture_output=True, env=env, cwd=path, timeout=90)
        except subprocess.TimeoutExpired:
            return "timeout"
        (path / "test.log").write_bytes(proc.stdout + proc.stderr)
        if (proc.returncode != 0 or f"test {test} ... ok".encode() not in proc.stdout
                or b"test result: ok. 1 passed; 0 failed; 0 ignored;" not in proc.stdout):
            print("failed", path, flush=True)
            return "fail"
        if encoder in VERIFY_MUX:
            verify_mux(path, encoder)
        return "pass"

    tasks = [(p, pair) for pair in jobs for p in PROVIDERS]
    with ThreadPoolExecutor(max_workers=a.jobs) as pool:
        results = dict(zip(tasks, pool.map(single, tasks), strict=True))
    for name, header, selected in (
        ("ports", ["suite", "source", "case", "path", "test", "api", "mode"], jobs[:len(cases)]),
        ("mixed-encoders", ["encoder", "test"], jobs[len(cases):]),
    ):
        out = a.work / (name + ".csv")
        with out.open("w") as f:
            writer = csv.writer(f, lineterminator="\n")
            writer.writerow([*header, *PROVIDERS])
            for test, enc in selected:
                fields = cases[test] if enc is None else [enc, test]
                writer.writerow(fields + [results[p, (test, enc)] for p in PROVIDERS])
        if a.check and out.read_bytes() != (ROOT / "docs/p16" / out.name).read_bytes():
            raise ValueError(f"Review changed results in {out}")
    if set(results.values()) != {"pass"}:
        raise RuntimeError(f"See per-process logs in {a.work}")
    print(f"Verified {len(cases)} public ports and {len(ENCODERS)} encoder reruns on both providers")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source", "prefix", "original", "rust", "modules", "heifio", "work"):
        parser.add_argument("--" + key, type=lambda s: Path(s).absolute(), required=True)
    parser.add_argument("--archive", type=Path,
                        default=ROOT / f"target/libheif-bench/libheif-{VERSION}.tar.gz")
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--jobs", type=int, default=2)
    run(parser.parse_args())
