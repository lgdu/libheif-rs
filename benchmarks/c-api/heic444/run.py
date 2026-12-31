#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Isolate HEVC 4:4:4 chroma QP mapping on Linux without linking either libheif."""

import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import shlex
import subprocess
import sys
from tempfile import TemporaryDirectory

import numpy as np

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "benchmarks/libheif"))
from fidelity import planar_pattern  # noqa: E402

ARCHIVE = "554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905"
COLUMNS = ("width height pattern depth q annexb_sha256 x265 max_qPiCb max_qPiCr "
           "diff_Y diff_U diff_V max_abs C_diff logged_diff qp51_diff RS_diff "
           "x265_sha256 C_sha256 logged_sha256 qp51_sha256 RS_sha256").split()


def digest(data):
    return sha256(data).hexdigest()


def build(work, archive):
    """Only the disposable diagnostic build may change the two non-420 assignments."""
    assert digest(archive.read_bytes()) == ARCHIVE, "expected the upstream libde265 1.1.3 tarball"
    src = work / "diag"
    src.mkdir()
    subprocess.check_call(["tar", "-xf", archive.resolve(), "-C", src, "--strip-components=1"])
    file = src / "libde265/transform.cc"
    original = file.read_text()
    old = "    qPCb = qPiCb;\n    qPCr = qPiCr;"
    assert original.count(old) == 1
    new = r'''    static const bool cap = std::getenv("QPC51") != nullptr;
    qPCb = (cap && qPiCb > 51) ? 51 : qPiCb;
    qPCr = (cap && qPiCr > 51) ? 51 : qPiCr;
    std::fprintf(stderr, "QP %d %d %d %d\n", qPiCb, qPiCr, qPCb, qPCr);'''
    file.write_text("#include <cstdio>\n#include <cstdlib>\n" + original.replace(old, new))
    out = work / "build"
    subprocess.check_call(["cmake", "-S", src, "-B", out, "-DCMAKE_BUILD_TYPE=Release",
                           "-DENABLE_SDL=OFF", "-DENABLE_DECODER=OFF", "-DENABLE_ENCODER=OFF",
                           "-DBUILD_SHARED_LIBS=ON"])
    subprocess.check_call(["cmake", "--build", out, "--parallel", "4", "--target", "de265"])
    flags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "--libs", "x265"], text=True))
    subprocess.check_call(["cc", "-std=c11", "-O2", HERE.parent / "p235/reconstruct.c", *flags,
                           "-o", work / "reconstruct"])
    subprocess.check_call(["c++", "-std=c++17", "-O2", HERE / "decode.cc", "-I", src, "-I", out,
                           "-L", out / "libde265", "-lde265", "-o", work / "raw"])
    return out / "libde265/libde265.so.0"


def provider(work, name, lib):
    directory = work / name
    directory.mkdir()
    (directory / "libde265.so.0").symlink_to(lib.resolve(strict=True))
    env = dict(os.environ, LD_LIBRARY_PATH=os.pathsep.join(filter(None, [
        str(directory), os.environ.get("LD_LIBRARY_PATH")
    ])))
    env.pop("QPC51", None)
    linked = subprocess.check_output(["ldd", work / "raw"], env=env, text=True).splitlines()
    assert not any(line.lstrip().startswith("libheif.so") for line in linked)
    [actual] = [line.split()[2] for line in linked if "libde265.so.0 =>" in line]
    assert lib.samefile(actual), (actual, lib)
    print(name, digest(lib.read_bytes()))
    return env


def cases():
    settings = {}
    with (ROOT / "docs/p23/p235-quality.csv").open(newline="") as f:
        for row in csv.DictReader(f):
            if row["decoder"].startswith("x265-"):
                w, h, depth, q = (int(row[k]) for k in ("width", "height", "depth", "q"))
                key = w, h, row["pattern"], depth, q, row["annexb_sha256"]
                settings.setdefault(key, {})[row["channel"]] = row
    assert len(settings) == 120
    return settings.items()


def compare(work, key, historic, providers):
    w, h, pattern, depth, q, nal_hash = key
    fmt = "yuv444p" + (str(depth) + "le" if depth > 8 else "")
    with (work / "q.yuv").open("wb") as stream:
        planar_pattern(stream, (w, h), pattern, fmt)
    version = subprocess.check_output([work / "reconstruct", *map(str, (w, h, depth, q))],
                                      cwd=work, text=True).strip()
    payload = (work / "x265.h265").read_bytes()
    recon = (work / "x265.yuv").read_bytes()
    assert digest(payload) == nal_hash, key

    def decode(env):
        result = subprocess.run([work / "raw", str(w), str(h), str(depth)], cwd=work, input=payload,
                                env=env, capture_output=True, check=True)
        assert len(result.stdout) == len(recon)
        log = [tuple(map(int, line.split()[1:])) for line in result.stderr.splitlines()
               if line.startswith(b"QP ")]
        return result.stdout, log

    (orig, _), (before, track), (after, changed), (alternate, _) = map(decode, providers)
    assert orig == before, ("diagnostic baseline", key)
    assert track and [t[:2] for t in track] == [t[:2] for t in changed]
    assert all((i, j) == (a, b) for i, j, a, b in track)
    assert all((min(i, 51), min(j, 51)) == (a, b) for i, j, a, b in changed)
    mb, mr = max(t[0] for t in track), max(t[1] for t in track)

    def planes(raw):
        return np.frombuffer(raw, dtype="<u2" if depth > 8 else "u1").astype(np.int32).reshape(3, h, w)

    dec, enc = planes(orig), planes(recon)
    delta = np.abs(dec - enc)
    counts = []
    for i, name in enumerate("YUV"):
        row = historic[name]
        pos = np.argwhere(delta[i])
        assert int(row["changed"]) == len(pos) and int(row["max_abs"]) == delta[i].max()
        counts.append(len(pos))
        if len(pos):
            y, x = pos[0]
            assert (int(row["x"]), int(row["y"])) == (x, y)
            assert (int(row["reference"]), int(row["result"])) == (dec[i, y, x], enc[i, y, x])
    outputs = (orig, before, after, alternate)
    return [*key, version, mb, mr, *counts, delta.max(), *(int(data != recon) for data in outputs),
            *map(digest, (recon, *outputs))]


def main():
    if not __debug__:
        raise RuntimeError("Run with Python assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("archive", "de265", "de265-rs", "report"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    if args.de265.samefile(args.de265_rs):
        parser.error("supply distinct libde265 and libde265-rs providers")
    with TemporaryDirectory() as directory:
        work = Path(directory).resolve()
        diagnostic = build(work, args.archive)
        original = provider(work, "reference", args.de265)
        logged = provider(work, "logging", diagnostic)
        rust = provider(work, "rust", args.de265_rs)
        providers = (original, logged, dict(logged, QPC51="1"), rust)
        rows = [dict(zip(COLUMNS, compare(work, key, history, providers), strict=True))
                for key, history in cases()]
    with args.report.open("w", newline="") as f:
        writer = csv.DictWriter(f, COLUMNS, lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    for key in ("C_diff", "logged_diff", "qp51_diff", "RS_diff"):
        selected = [r for r in rows if r[key]]
        print(key, len(selected), "settings,", len({r["annexb_sha256"] for r in selected}), "streams")
    assert all(not r["qp51_diff"] and not r["RS_diff"] for r in rows)


if __name__ == "__main__":
    main()
