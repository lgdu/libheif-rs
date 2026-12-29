#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify layered HEVC primaries against libheif and a separate Apple compositor."""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
from struct import iter_unpack
import subprocess
import tempfile
from xml.etree import ElementTree

from p182_grid import client, invoke, require

LABELS = ("opaque", *(f"{shape}-{depth}-{prem}"
                      for shape in ("all", "coded-base", "coded-gain")
                      for depth in (8, 10, 12) for prem in (0, 1)))


def linear(code):
    x = code / 255
    return x / 12.92 if x <= .04045 else ((x + .055) / 1.055) ** 2.4


def gain_at(plane, x, y):
    # Sample pixel centres, extend the first and last texel at the edge.
    u, v = max(0, min(63, (x-.5)/2)), max(0, min(63, (y-.5)/2))
    i, j = int(u), int(v)
    fx, fy = u-i, v-j

    def row(k):
        return plane[64*k+i]*(1-fx) + plane[64*k+min(i+1, 63)]*fx
    g = (row(j)*(1-fy) + row(min(j+1, 63))*fy) / 255
    return g/4.5 if g < .081 else ((g + .099) / 1.099) ** (1/.45)


def validate(label, raw, pixels):
    header, data = raw.split(b"\n", 1)
    gain_id, alpha, prem, size = map(int, header.split())
    depth = 0 if label == "opaque" else int(label.split("-")[-2])
    require(alpha == int(bool(depth)) and prem == int(label.endswith("-1")), label)
    packet, texture, rgb = data[:size], data[size:size+4096], data[size+4096:]
    require(len(rgb) == 128*128*4 and len(pixels) == 128*128*8, label)
    xml = ElementTree.fromstring(packet)
    node = xml.find(".//{http://www.w3.org/1999/02/22-rdf-syntax-ns#}Description")
    ns = "{http://ns.apple.com/HDRGainMap/1.0/}HDRGainMap"
    require(node is not None and node.get(ns+"Version") == "131072", label)
    headroom = float(node.attrib[ns+"Headroom"])
    require(headroom == 4.5, label)
    for i, sample in enumerate(texture):
        j = (4 + i//64)*72 + 4 + i%64
        require(sample == (j*27 + j//17) % 256, "misplaced gain sample")
    error = 0
    maximum = (1 << depth) - 1 if alpha else 1
    for i, rgba in enumerate(iter_unpack("<4H", pixels)):
        x, y = i%128, i//128
        j = (y+8)*144 + x+8
        a = (j*29 + j//41) & maximum if alpha else maximum
        require(rgba[3] == (a*65535 + maximum//2)//maximum, "lost coverage precision")
        factor = (1 + (headroom-1)*gain_at(texture, x, y)) / headroom
        for channel in range(3):
            k = j*3+channel
            code = (k*23 + k//53) % 213
            if prem:
                code = (code*a + maximum//2)//maximum
            require(rgb[4*i+channel] == code, "misplaced base pixel")
            if prem and a:
                code = min(255, (code*maximum + a//2)//a)
            expected = int(linear(code)*factor*65535 + .5)
            error = max(error, abs(rgba[channel]-expected))
    require(error <= 1, f"{label} HDR difference {error}")
    return [label, gain_id, depth, prem, headroom, error,
            *[sha256(p).hexdigest() for p in (rgb, texture)]]


def compare(args, work):
    providers = [(args.prefix / "lib/libheif.so.1").resolve(strict=True), args.rust.resolve(strict=True)]
    require(not providers[0].samefile(providers[1]), "independent providers required")
    reader = client(work / "apple", "p20_apple.c", args.prefix, providers)
    if not args.samples:
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-heic", "--features", "encode",
                        "--lib", "layered_apple_hdr_matches_flat_renditions"], check=True,
                       env=dict(os.environ, HEIF_P20_APPLE_OUTPUT=str(work)))
    for label in LABELS:
        fixture = (args.samples or work) / f"{label}.heic"
        samples = [invoke([reader, fixture, str(n)], lib) for n in (1, 4) for lib in providers]
        require(all(s == samples[0] for s in samples), f"{label} reader bytes differ")
        yield validate(label, samples[0], fixture.with_suffix(".rgba16").read_bytes())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("prefix", "rust", "samples", "output"):
        parser.add_argument("--" + arg, type=Path, required=arg != "samples")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        rows = list(compare(args, Path(work)))
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(("layout", "gain_id", "alpha_depth", "prem", "headroom", "max_rgb16_delta",
                         "rgba8_sha256", "gain_y8_sha256"))
        writer.writerows(rows)
    print(f"{len(rows)} Apple gain files, {4*len(rows)} C reads. Maximum RGB16 delta "
          f"{max(r[5] for r in rows)}. Alpha16 exact.")
