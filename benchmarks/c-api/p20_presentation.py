#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check rendition order and independent display properties through three readers."""
import argparse
import csv
from hashlib import sha256
import io
import os
from pathlib import Path
import subprocess
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

from p162_layers import HERE
from p182_grid import client, invoke, require

VARIANTS = ("flat-base", "flat-alternate", "grid-base", "grid-alternate",
            "covered-base", "covered-alternate", "pq", "hlg")
ICC = "328 de74a081b70f1879"
EMPTY = "0 cbf29ce484222325"
CLLI = "1065 311"
MDCV = "8500 39850 6550 2300 35400 14600 15635 16450 10000000 50"


def properties(metadata, avif, path, providers):
    reverse = path.stem in ("pq", "hlg")
    first = int(not path.stem.endswith("-base"))
    covered = int(path.stem.startswith("covered-"))
    base, tone = (EMPTY, ICC) if reverse else (ICC, EMPTY)
    base_light, tone_light = (CLLI, "0 0") if reverse else ("0 0", CLLI)
    spec = f"1 1 1 2 0 0 {base} {CLLI} {MDCV}" if reverse else f"2 0 0 1 1 1 {base}"
    ref, rust = (invoke([metadata, path], provider) for provider in providers)
    require(ref == rust, f"{path} differing altr, ICC or static metadata")
    primary, derived, rest = ref.decode().strip().split(" ", 2)
    require(int(primary) > 0 and int(derived) > 0 and primary != derived and
            rest == f"{first} {spec}", f"{path} unexpected properties {ref}")
    selection = ""
    if path.suffix == ".avif":
        # libavif honours the first supported entity in altr. With a primary
        # preference no gain image should be returned, even with CONTENT_ALL.
        desc = f"132 130 {10 if reverse else 8} {covered} {covered} {base} {base_light}"
        if first:
            desc += f" 66 65 {tone} {tone_light}"
        decoded = invoke([avif, path]).decode().strip()
        require(decoded == desc, f"{path} expected {desc}, got {decoded}")
        selection = "base+gain" if first else "base"
    return (primary, derived, "alternate" if first else "base", "alternate" if reverse else "base",
            "base" if reverse else "alternate", selection)


def check_card_pair(base, active):
    """Our synthetic files have one version-zero altr with two 32-bit IDs."""
    header = b"\0\0\0\x1caltr\0\0\0\0"
    require(base.count(header) == 1, "missing or repeated display selection")
    i = base.index(header) + 16
    require(len(base) >= i+12 and int.from_bytes(base[i:i+4], "big") == 2,
            "expected two display versions")
    first, second = base[i+4:i+8], base[i+8:i+12]
    require(first != second and active == base[:i+4] + second + first + base[i+12:],
            "base and active controls must differ only in altr order")


def card_results(folder, metadata, digest, avif, providers):
    """Three matched display controls per codec. The renderer is checked in Rust."""
    for ext in ("avif", "heic"):
        paths = [folder / f"card-{name}.{ext}" for name in ("base", "active", "zero")]
        check_card_pair(paths[0].read_bytes(), paths[1].read_bytes())
        ref, rust = (invoke([digest, *paths], provider) for provider in providers)
        require(ref == rust, f"{ext} display card pixels differ from libheif")
        pixels = list(csv.DictReader(io.StringIO(ref.decode())))
        require(len(pixels) == 3 and len({r["base_fnv64"] for r in pixels}) == 1,
                f"{ext} display cards need identical base pixels")
        require(pixels[0]["gain_fnv64"] == pixels[1]["gain_fnv64"] != pixels[2]["gain_fnv64"],
                f"{ext} display cards need a shared nonzero gain and a separate zero control")
        for i, (path, row) in enumerate(zip(paths, pixels, strict=True)):
            require(row["file"] == str(path) and row["base_size"] == "768x512" and
                    row["gain_size"] == "384x256" and row["base_bits"] == row["gain_bits"] == "10", row)
            a, b = (invoke([metadata, path], provider) for provider in providers)
            require(a == b, f"{path} card presentation differs")
            primary, derived, first, *_ = a.decode().split()
            require(int(primary) > 0 and int(derived) > 0 and primary != derived
                    and first == str(int(i != 0)), f"{path} unexpected rendition order")
            selected = ""
            if ext == "avif":
                actual = invoke([avif, path]).decode().strip()
                desc = f"768 512 8 0 0 {EMPTY} 0 0"
                if i:
                    desc += f" 384 256 {EMPTY} 0 0"
                require(actual == desc, f"{path} expected {desc}, got {actual}")
                selected = "base+gain" if i else "base"
            yield (path.name, "alternate" if i else "base", selected,
                   row["base_size"], row["gain_size"], "equal", "equal")


def card_kit(target, folder, report):
    """Include only the six controls and their instructions. Never glob the input directory."""
    fields = ["file", "device", "os", "app", "hdr_setting", "screen_brightness",
              "can_open", "observed_pattern", "left_cd_m2", "middle_cd_m2", "right_cd_m2", "notes"]
    data = io.StringIO()
    writer = csv.writer(data, lineterminator="\n")
    writer.writerow(fields)
    files = {"README.md": (HERE.parents[1] / "docs/p20-display.zh-CN.md").read_bytes(),
             "verification.csv": report.read_bytes()}
    for ext in ("avif", "heic"):
        for name in ("base", "active", "zero"):
            filename = f"card-{name}.{ext}"
            files[filename] = (folder / filename).read_bytes()
            writer.writerow([filename] + [""] * (len(fields)-1))
    files["observations.csv"] = data.getvalue().encode()
    with ZipFile(target, "w", compression=ZIP_DEFLATED) as z:
        for name, body in files.items():
            z.writestr(name, body)
        z.writestr("SHA256SUMS", "".join(f"{sha256(body).hexdigest()}  {name}\n"
                                        for name, body in files.items()))


def compare(args, work):
    providers = [(args.prefix / "lib/libheif.so.1").resolve(strict=True), args.rust.resolve(strict=True)]
    require(not providers[0].samefile(providers[1]), "independent providers required")
    metadata = client(work / "metadata", "p20_presentation.c", args.prefix, providers)
    digest = client(work / "digest", "p162_gain.c", args.prefix, providers)
    avif = work / "avif"
    invoke(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-DUSE_AVIF",
            "-I", args.avif / "source/include", HERE / "p20_presentation.c",
            args.avif / "build/libavif.a", "-ldav1d", "-pthread", "-lm", "-o", avif])
    if not args.samples:
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-avif", "-p", "heif-heic",
                        "--features", "encode", "--lib", "gain::tests::presentation"], check=True,
                       env=dict(os.environ, HEIF_P20_PRESENTATION_OUTPUT=str(work)))
    files = [(args.samples or work) / f"{label}.{ext}"
             for ext in ("avif", "heic") for label in VARIANTS]
    ref, rust = (invoke([digest, *files], provider) for provider in providers)
    require(ref == rust, "decoded base or gain differs from libheif")
    pixels = csv.DictReader(io.StringIO(ref.decode()))
    seen = {}
    for path, row in zip(files, pixels, strict=True):
        require(row["file"] == str(path) and row["base_size"] == "132x130" and
                row["gain_size"] == "66x65" and row["base_bits"] == row["gain_bits"] == "10", row)
        checksums = row["base_fnv64"], row["gain_fnv64"]
        kind = path.stem.split("-")[0]
        require(seen.setdefault(kind, checksums) == checksums, f"{path} lossless pixels changed")
        yield (path.name, *properties(metadata, avif, path, providers), *checksums)
    if args.cards:
        rows = list(card_results(args.samples or work, metadata, digest, avif, providers))
        with args.cards.open("w", newline="") as f:
            writer = csv.writer(f, lineterminator="\n")
            writer.writerow(("file", "preferred", "strict_libavif", "base", "gain",
                             "base_vs_libheif", "gain_vs_libheif"))
            writer.writerows(rows)
        if args.kit:
            card_kit(args.kit, args.samples or work, args.cards)
        print(f"{len(rows)} display cards match libheif, 3 selections match libavif")


def main():
    parser = argparse.ArgumentParser()
    for arg in ("prefix", "rust", "output", "samples", "avif"):
        parser.add_argument("--" + arg, type=Path, required=arg != "samples")
    parser.add_argument("--cards", type=Path, help="also check the six synthetic HDR display cards")
    parser.add_argument("--kit", type=Path, help="write a ZIP for offline device testing")
    args = parser.parse_args()
    if args.kit and not args.cards:
        parser.error("--kit requires --cards")
    paths = [path.resolve() for path in (args.output, args.cards, args.kit) if path]
    if len(set(paths)) != len(paths):
        parser.error("output, cards and kit need different paths")
    with tempfile.TemporaryDirectory() as folder:
        rows = list(compare(args, Path(folder)))
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(("file", "primary_id", "tone_id", "preferred", "icc", "clli_mdcv",
                         "strict_libavif", "base_rgba10_fnv64", "gain_rgba10_fnv64"))
        writer.writerows(rows)
    print(f"{len(rows)} ISO pairs match libheif, 8 AVIF rendition selections match libavif")


if __name__ == "__main__":
    main()
