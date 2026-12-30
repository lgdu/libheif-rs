#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare installed clients' exit status and artifacts, including failed writes."""

import argparse
import csv
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile

from package_cli import png


def trial(program, provider, root, args, output):
    env = dict(os.environ, LC_ALL="C", LD_BIND_NOW="1", LIBHEIF_PLUGIN_PATH=str(root / "empty"))
    env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, (str(provider), env.get("LD_LIBRARY_PATH"))))
    result = subprocess.run([program, *args], env=env, capture_output=True, cwd=root, timeout=45)
    if result.returncode < 0:
        raise ValueError(f"{program.name} terminated by signal {-result.returncode}")
    payload = output.read_bytes() if output and output.is_file() else b""
    # heif-dec prints an open error to stderr but exits zero when the
    # destination directory is absent. Preserve this independent CLI result.
    if output and not output.parent.exists() and not result.stderr:
        raise ValueError(f"{program.name} omitted write diagnostic")
    return result.returncode, bool(result.stderr or result.stdout), payload


def run(args, work):
    legacy = work / "prefix"
    subprocess.run(
        [
            os.getenv("CC", "cc"),
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I",
            args.original.parent / "include",
            Path(__file__).with_name("p217_prefix.c"),
            "-L",
            args.original,
            "-lheif",
            "-o",
            legacy,
        ],
        check=True,
    )
    for codec, source in (
        ("libde265", "examples/example.heic"),
        ("dav1d", "tests/data/clap_cropped_irot_imir.avif"),
    ):
        rows = []
        for lib in [args.original, args.rust]:
            env = dict(
                os.environ,
                LD_LIBRARY_PATH=os.pathsep.join(filter(None, (str(lib), os.getenv("LD_LIBRARY_PATH")))),
                LIBHEIF_PLUGIN_PATH=str(work / "empty"),
            )
            text = subprocess.check_output(
                [legacy, codec, args.source / source], env=env, text=True, timeout=60
            )
            rows.append(text.splitlines())
        if rows[0] != rows[1] or len(rows[0]) != 13:
            raise ValueError(f"legacy option mismatch {rows}")
        for row in rows[0]:
            yield ["prefix", codec, *row.split(",")]


def commands(args, work):
    rows = []
    for ext in ("avif", "heic"):
        files = []
        for author, lib in enumerate((args.original, args.rust)):
            name = work / f"样本 {author}.{ext}"
            code, _, payload = trial(
                args.tools / "heif-enc", lib, work, ["-q", "72", "-o", name, "颜色 01.png"], name
            )
            if code or len(payload) < 128:
                raise ValueError(f"invalid {ext} write from {author}")
            files.append(name)
        if files[0].stat().st_size != files[1].stat().st_size:
            raise ValueError(f"encoded size drift {ext}")
        bad = work / f"短文件.{ext}"
        bad.write_bytes(files[0].read_bytes()[:12])
        tests = [
            ("missing", "heif-info", [f"missing.{ext}"], None),
            ("truncated", "heif-info", [bad], None),
            ("short-decode", "heif-dec", ["--strict", bad], ".png"),
            ("short-thumb", "heif-thumbnailer", ["-s", "48", bad], ".png"),
            ("bad-extension", "heif-dec", [files[1]], ".unknown"),
            ("read-missing", "heif-enc", ["missing.png", "-o"], f".{ext}"),
            ("write-png", "heif-dec", [files[0]], "/image.png"),
            ("write-coded", "heif-enc", ["颜色 01.png", "-o"], f"/image.{ext}"),
        ]
        for i, file in enumerate(files):
            tests.extend(
                [
                    (f"rgba-{i}", "heif-dec", ["--strict", file], ".png"),
                    (f"thumb-{i}", "heif-thumbnailer", ["-p", "-s", "48", file], ".png"),
                    (f"alias-{i}", "heif-convert", ["--strict", file], ".png"),
                ]
            )
        for case, tool, argv, suffix in tests:
            pair = []
            for i, lib in enumerate((args.original, args.rust)):
                dest = work / (f"结果 {ext} {case} {i}" + suffix) if suffix else None
                pair.append(trial(args.tools / tool, lib, work, [*argv, dest] if dest else argv, dest))
            (rc0, d0, p0), (rc1, d1, p1) = pair
            success = case.startswith(("rgba-", "thumb-", "alias-"))
            if rc0 != rc1 or p0 != p1 or bool(p0) != success or (success and rc0):
                raise ValueError((ext, case, rc0, rc1, len(p0), len(p1)))
            if not success and not (d0 and d1 and (rc0 or case == "write-png")):
                raise ValueError(("unreported error", ext, case, rc0, d0, d1))
            digest = hashlib.sha256(p0).hexdigest() if p0 else "-"
            rows.append([tool, ext, case, rc0, rc1, digest])
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("tools", "source", "original", "rust", "output"):
        parser.add_argument("--" + name, type=lambda p: Path(p).resolve(), required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output) as tmp:
        work = Path(tmp)
        (work / "empty").mkdir()
        (work / "颜色 01.png").write_bytes(png(8))
        options = list(run(args, work))
        results = commands(args, work)
        for name, header, rows in (
            ("legacy", "client decoder case flag result value", options),
            ("commands", "client codec case reference rust png_sha256", results),
        ):
            with (args.output / (name + ".csv")).open("w", newline="") as f:
                out = csv.writer(f, lineterminator="\n")
                out.writerow(header.split())
                out.writerows(rows)
            print(name, len(rows))


if __name__ == "__main__":
    main()
