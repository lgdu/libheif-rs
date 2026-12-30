#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Device-profile interoperability, color precision and a measured chart replay."""

import argparse
import csv
import io
from hashlib import sha256
from itertools import product
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from urllib.parse import quote

import numpy as np

from p182_grid import client, invoke, require
from p214_icc import lcms

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from pinned_input import fetch


def inputs(cache, download):
    refs = json.loads((HERE / "p218_profiles.json").read_text())
    cache.mkdir(parents=True, exist_ok=True)
    for row in refs:
        label = row["id"]
        key = row["kind"]
        remote = row["remote"]
        path = cache / (label + Path(remote).suffix)
        if not path.is_file() and download:
            require(row["src"] in ("hughsie/colord", "eoyilmaz/displaycal-py3"), "unexpected source")
            url = f"https://raw.githubusercontent.com/{row['src']}/{row['commit']}/{quote(remote)}"
            with tempfile.TemporaryDirectory(dir=cache) as stage:
                tmp = Path(stage) / "download"
                fetch(url, tmp, 4 << 20)
                require(sha256(tmp.read_bytes()).hexdigest() == row["sha256"], "invalid reference data")
                tmp.replace(path)
        require(sha256(path.read_bytes()).hexdigest() == row["sha256"], f"wrong {label} profile")
        yield label, key, path


def chart(data):
    # The first table of this pinned CTI3 stores percent RGB and relative
    # measured XYZ. The subsequent calibration table is a different object.
    head, series = data.split(b"BEGIN_DATA\n", 1)
    require(b"SAMPLE_ID RGB_R RGB_G RGB_B XYZ_X XYZ_Y XYZ_Z" in head, "chart columns")
    cells = np.array([line.split() for line in series.split(b"END_DATA", 1)[0].splitlines()], float)
    require(cells.shape == (175, 7) and np.all(np.isfinite(cells)), "chart size")
    return np.rint(cells[:, 1:4] * 655.35).astype("<u2"), cells[:, 4:] / 100


def chart_error(measured, linear):
    # Compare the chart in D50 Lab, without clipping to the BT.2020 cube.
    # This describes the model fit on the measured target, not a new
    # calibration session or a display-quality threshold.
    bradford = np.array(
        [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]]
    )
    d50 = np.array([0.9642, 1, 0.8249])

    def adapt(white):
        return np.linalg.inv(bradford) @ np.diag((bradford @ d50) / (bradford @ white)) @ bradford

    def lab(xyz):
        f = xyz / d50
        f = np.where(f > (6 / 29) ** 3, np.cbrt(f), f * 841 / 108 + 4 / 29)
        x, y, z = f.T
        return np.column_stack([116 * y - 16, 500 * (x - y), 200 * (y - z)])

    d65 = np.array([0.3127 / 0.329, 1, (1 - 0.3127 - 0.329) / 0.329])
    basis = np.array([[0.708, 0.292, 0], [0.170, 0.797, 0.033], [0.131, 0.046, 0.823]]).T
    xyz2020 = basis @ np.diag(np.linalg.solve(basis, d65))
    given = lab(measured @ adapt(measured[0]).T)
    predicted = lab(linear @ (adapt(d65) @ xyz2020).T)
    return np.linalg.norm(predicted - given, axis=1)


def convert(worker, path, mode, intent, values, missing):
    trial = subprocess.run(
        [worker, path, str(intent), mode], input=values.tobytes(), capture_output=True, timeout=20
    )
    if missing:
        kind = b"A2B" if mode == "source" else b"B2A"
        require(
            trial.returncode == 1
            and b"missing ICC " + kind + b" intent" in trial.stderr
            and not trial.stdout,
            ("unexpected intent fallback", trial.returncode, trial.stderr),
        )
        return None
    require(trial.returncode == 0, (mode, intent, trial.stderr))
    pixels = np.frombuffer(trial.stdout, dtype="<f8" if mode == "source" else "<u2").reshape(-1, 3)
    require(pixels.shape == values.shape and np.isfinite(pixels).all(), "invalid transform size")
    return pixels if mode == "source" else pixels / 65535.0


def codes(linear):
    return np.rint(np.clip(linear, 0, 1) * 65535).astype(int)


def numerical(worker, devices, patches):
    measured, xyz = chart(patches.read_bytes())
    levels = [0, 1, 128, 512, 1024, 2193, 4096, 8191, 16383, 16384, 16385, 32768, 49152, 65535]
    ramp = np.array(list(product(levels, repeat=3)), dtype="<u2")
    vectors = np.vstack([ramp, measured])
    results, fit = [], []
    for label, kind, path in devices:
        if label == "D5":
            require(patches.read_bytes().strip() in path.read_bytes(), "chart does not match profile")
        for intent, mode in product(range(4), ("source", "display", "hdr-clip", "hdr-shoulder")):
            missing = kind == "lut" and intent == 2
            decoded = convert(worker, path, mode, intent, vectors, missing)
            row = [label, kind, intent, mode]
            if missing:
                results.append([*row, "missing-table", 0, "", "", "", ""])
                continue
            values = vectors / 65535.0
            if mode.startswith("hdr"):
                values *= 4  # Source headroom 8, display headroom 2.
                if mode == "hdr-shoulder":
                    y = values @ [0.2627, 0.678, 0.0593]
                    values *= ((1 + y / 16) / (1 + y))[:, None]
            raw, ver = lcms((values.ravel() * 65535).tolist(), path, intent, mode == "source")
            ref = np.asarray(raw).reshape(-1, 3)
            delta = abs(codes(decoded) - codes(ref))
            n = int(np.sum((values > 1).any(axis=1))) if mode.startswith("hdr") else 0
            results.append(
                [*row, "checked", len(values), n, ver, f"{delta.mean():.6f}", int(delta.max())]
            )
            if label == "D5" and mode == "source" and intent == 1:
                for who, prediction in [("Little CMS", ref), ("Rust", decoded)]:
                    error = chart_error(xyz, prediction[-len(xyz) :])
                    fit.append(
                        [
                            label,
                            who,
                            len(error),
                            *(
                                f"{v:.5f}"
                                for v in (
                                    np.mean(error),
                                    np.median(error),
                                    np.percentile(error, 95),
                                    np.max(error),
                                )
                            ),
                        ]
                    )
    return results, fit


def cross_read(work, devices, prefix, rust):
    libs = [(prefix / "lib/libheif.so.1").resolve(strict=True), rust.resolve(strict=True)]
    require(not libs[0].samefile(libs[1]), "identical ABI providers")
    exe = client(work / "client", "p218_device.c", prefix, libs)
    for label, _, profile in devices:
        for codec in ("heic", "avif"):
            for writer, lib in zip(("libheif", "rust"), libs, strict=True):
                src = work / f"fixture.{codec}"
                if src.exists():
                    src.unlink()
                invoke([exe, "write", codec, profile, src], lib)
                a, b = (invoke([exe, "read", codec, profile, src], reader) for reader in libs)
                require(a == b and len(a) == 64 * 64 * 4, (label, codec, writer, "RGBA drift"))
                yield [
                    label,
                    codec,
                    writer,
                    profile.stat().st_size,
                    "exact",
                    "exact",
                    sha256(a).hexdigest(),
                ]


def layers(work, folder, prefix, rust):
    libs = [(prefix / "lib/libheif.so.1").resolve(strict=True), rust.resolve(strict=True)]
    exe = client(work / "layers", "p162_gain.c", prefix, libs)
    cases = [("uniform", "avif", "76x80"), ("uniform", "heic", "76x80"), ("nonuniform", "avif", "75x79")]
    seen = {}
    for name, codec, dims in cases:
        inputs = [folder / f"{name}-{kind}.{codec}" for kind in ("grid", "control")]
        a, b = (invoke([exe, *inputs], lib) for lib in libs)
        require(a == b, f"{name} {codec} C layers differ")
        first, control = csv.DictReader(io.StringIO(a.decode()))
        require(
            [first.pop("file"), control.pop("file")] == list(map(str, inputs)) and first == control,
            "transformed C planes differ",
        )
        require(
            first["base_size"] == "114x120"
            and first["gain_size"] == dims
            and first["base_bits"] == first["gain_bits"] == "10",
            "invalid aperture",
        )
        for stops, primaries in enumerate(("sRGB", "Display P3", "BT.2020")):
            # The Rust tests compare this independently oriented raster with
            # both schedules of the transformed file before saving the report.
            raw = (folder / f"{name}-{stops}.{codec}.rgba").read_bytes()
            require(len(raw) == 114 * 120 * 8, "HDR geometry")
            hashes = first["base_fnv64"], first["gain_fnv64"], sha256(raw).hexdigest()
            require(seen.setdefault((name, stops), hashes) == hashes, "lossless codec drift")
            yield [name, codec, first["base_size"], dims, stops, primaries, *hashes]


def report(out, name, header, rows):
    with (out / (name + ".csv")).open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(header.split())
        writer.writerows(rows)
    print(name, len(rows), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ["prefix", "rust", "runner", "cache", "layers", "output"]:
        parser.add_argument("--" + name, type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--download", action="store_true")
    args = parser.parse_args()
    data = list(inputs(args.cache, args.download))
    devices = [r for r in data if r[1] != "patches"]
    (patches,) = [p for _, k, p in data if k == "patches"]
    require(len(devices) == 7 and len(set(label for label, _, _ in devices)) == 7, "profile inventory")
    out = args.output
    out.mkdir(parents=True, exist_ok=True)
    values, fit = numerical(args.runner, devices, patches)
    checked = [r for r in values if r[4] == "checked"]
    require(
        len(checked) == 100 and sum(r[4] == "missing-table" for r in values) == 12,
        "wrong transform inventory",
    )
    require(all(r[5] == 2919 and 0 <= r[-1] <= 8 for r in checked), "ICC precision drift")
    require(
        all(r[2] == 175 and float(r[3]) < 0.08 and float(r[-1]) < 1.5 for r in fit),
        "unexpected chart fit",
    )
    report(
        out,
        "devices",
        "profile type intent operation result pixels over_peak lcms mean_codes max_codes",
        values,
    )
    report(out, "chart", "profile provider patches mean_dE76 median_dE76 p95_dE76 max_dE76", fit)
    with tempfile.TemporaryDirectory(dir=out) as work:
        rows = list(cross_read(Path(work), devices, args.prefix, args.rust))
        cropped = list(layers(Path(work), args.layers, args.prefix, args.rust))
    require(len(cropped) == 9, "incomplete crop replay")
    report(
        out,
        "apertures",
        "scale codec base gain stops output base_fnv64 gain_fnv64 rgba16_sha256",
        cropped,
    )
    report(out, "icc_read", "profile codec writer bytes handle decoded rgba_sha256", rows)
    require(len(values) == 112 and len(fit) == 2 and len(rows) == 28, "incomplete device replay")


if __name__ == "__main__":
    main()
