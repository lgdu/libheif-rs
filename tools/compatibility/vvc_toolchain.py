#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare clean GCC and Clang builds with the same nine synthetic VVC inputs."""

import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import platform
import re
import tempfile

from vvc_dispatch import PREVIEW, linked, modes, planes, require, run

SOURCES = {
    "3.3.0": ("refs/tags/v3.3.0", "8b09dbd3e3ea76972a6a2fb59e96b81a9c953f414e69f8a1b5a23eeca5bc2600"),
    "3.4.0-dev": (PREVIEW, "decd99b2374852b8643d7e66f029b0c12f25457328e6b52f8eedfe7d3ec7b39a"),
}
FIELDS = (
    "arch compiler version flags dispatch effective encoder quality packet_sha256 plane bytes "
    "different first_x first_y max_delta direct_sha256 ffmpeg_sha256"
).split()


def cases(folder):
    """Only the P22 synthetic vectors are allowed to cross the job boundary."""
    known = {}
    for machine in ("aarch64", "x86_64"):
        with Path(f"docs/p22/vvc-dispatch-{machine}.csv").open() as f:
            for row in csv.DictReader(f):
                name = row["encoder"] + "-" + row["quality"]
                packet, refs = known.setdefault(name, (row["packet_sha256"], {}))
                digest = row["ffmpeg_sha256"]
                require(
                    packet == row["packet_sha256"] and refs.setdefault(row["plane"], digest) == digest,
                    f"reference mismatch for {name}",
                )
    require(
        len(known) == 9 and len({v[0] for v in known.values()}) == 8,
        "expected 9 settings and 8 payloads",
    )
    require({p.name for p in folder.glob("*.266")} == {k + ".266" for k in known}, "unexpected vectors")
    for name, (packet, refs) in sorted(known.items()):
        vector = folder / (name + ".266")
        require(
            not vector.is_symlink() and sha256(vector.read_bytes()).hexdigest() == packet,
            f"wrong packet {name}",
        )
        expected = run(
            [
                "ffmpeg",
                "-v",
                "error",
                "-threads",
                "1",
                "-f",
                "vvc",
                "-i",
                vector,
                "-frames:v",
                "1",
                "-pix_fmt",
                "yuv420p",
                "-f",
                "rawvideo",
                "-",
            ]
        )
        require({p[0]: p[-1] for p in planes(expected, expected)} == refs, f"reference changed {name}")
        yield vector, packet, expected


def dispatches():
    yield from modes()
    if platform.machine() == "x86_64":
        flags = set(
            next(
                line.split(":")[1]
                for line in Path("/proc/cpuinfo").read_text().splitlines()
                if line.startswith("flags")
            ).split()
        )
        for index, (flag, label) in enumerate(
            [("sse4_1", "sse41"), ("sse4_2", "sse42"), ("avx", "avx"), ("avx2", "avx2")], 1
        ):
            if flag in flags:
                yield label, index


def compare(compiler, vectors, output):
    arch = platform.machine()
    root = Path(os.environ.get("VVC_TOOLCHAINS", "target/vvc-toolchains")) / compiler / "installed"
    build = (root / "compiler.txt").read_text().splitlines()[0]
    require(("g++-14" if compiler == "gcc" else "clang version 19") in build, f"wrong compiler {build}")
    targets = list(dispatches())
    require(len(targets) > 2, "SIMD unavailable")
    for version, (revision, source_hash) in SOURCES.items():
        for variant in ("default", "no-alias"):
            prefix = root / f"{version}-{variant}"
            flags = "-O2 -DNDEBUG" + (" -fno-strict-aliasing" if variant == "no-alias" else "")
            require(
                (prefix / "settings.txt").read_text().splitlines() == [revision, source_hash, flags],
                f"unexpected build {prefix}",
            )
            app = prefix / "bin/vvdecapp"
            env = dict(os.environ, LD_LIBRARY_PATH=str(prefix / "lib"))
            env.pop("LD_PRELOAD", None)
            require(
                linked(app, env, "libvvdec.so.3").samefile(prefix / "lib/libvvdec.so.3"), "wrong library"
            )
            require(
                run([app, "--version"], env).decode().strip().endswith("version " + version),
                f"version mismatch {prefix}",
            )
            for mode, flag in targets:
                failed, unique, peak = 0, set(), 0
                for vector, packet, expected in vectors:
                    log = run([app, "--simd", str(flag), "-t", "1", "-b", vector, "-o", output], env)
                    detected = re.findall(rb"SIMD=([^;\]]+)", log)
                    require(len(detected) == 1, f"missing dispatch {log[:150]}")
                    effective = detected[0].decode()
                    label = "rdm" if effective == "NEON_RDM" else re.sub("[._]", "", effective.lower())
                    require(
                        label in ({m for m, f in targets if f > 0} if flag == -1 else {mode}),
                        f"dispatch mismatch {mode} => {effective}",
                    )
                    data = output.read_bytes()
                    output.unlink()
                    if mode == "scalar" or arch == "x86_64" or variant == "no-alias":
                        require(data == expected, f"control mismatch {prefix} {mode} {vector}")
                    if data != expected:
                        failed += 1
                        unique.add(packet)
                    for plane in planes(data, expected):
                        peak = max(peak, plane[5])
                        yield [
                            arch,
                            build,
                            version,
                            flags,
                            mode,
                            effective,
                            *vector.stem.split("-"),
                            packet,
                            *plane,
                        ]
                print(
                    compiler,
                    version,
                    variant,
                    mode,
                    f"{failed}/9 settings, {len(unique)}/8 payloads differ, peak {peak}",
                )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("verify", "gcc", "clang"))
    parser.add_argument("--output", type=Path, default=Path("target/conditional/p234"))
    args = parser.parse_args()
    vectors = list(cases(Path(os.environ["VVC_VECTOR_DIR"])))
    if args.mode == "verify":
        return
    args.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as work:
        rows = list(compare(args.mode, vectors, Path(work) / "frame.yuv"))
    with (args.output / f"vvc-{platform.machine()}-{args.mode}.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(FIELDS)
        writer.writerows(rows)


if __name__ == "__main__":
    main()
