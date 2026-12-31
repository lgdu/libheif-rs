#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay unmarked JPEG as known coverage, without inferring polarity from ICC."""

import argparse
import csv
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from PIL import Image, ImageCms

from measure import HERE, check, get, reference, run, write


def app2(profile):
    blocks = [profile[i : i + 65000] for i in range(0, len(profile), 65000)]
    return b"".join(
        b"\xff\xe2" + (len(b) + 16).to_bytes(2, "big") + b"ICC_PROFILE\0" + bytes([i, len(blocks)]) + b
        for i, b in enumerate(blocks, 1)
    )


def inputs(root, fetch):
    with (HERE / "coverage.csv").open() as f:
        for row in csv.DictReader(f):
            yield row["case"], get(root, row, fetch, ".tif").read_bytes(), b""
    # Separate controls derived from real YCCK photos. Decode the source
    # with Pillow, then encode its central patch as direct JPEG in a
    # separated TIFF. The JPEG APP2 payload preserves the input device ICC.
    for case in ("TwelveMonkeys0", "TwelveMonkeys1"):
        with Image.open(root / (case + ".jpg")) as im:
            check(im.mode == "CMYK" and im.info.get("adobe_transform") == 2)
            profile = im.info["icc_profile"]
            x, y = im.width // 2, im.height // 2
            patch = im.crop((x - 64, y - 64, x + 64, y + 64))
            f = BytesIO()
            patch.save(f, format="TIFF", compression="jpeg", quality=95, tiffinfo={278: 128, 332: 1})
            yield case + "-derived", f.getvalue(), profile


def check_tiff(name, payload, profile):
    image = Image.open(BytesIO(payload))
    tags = image.tag_v2
    check(image.mode == "CMYK" and tags[262] == 5 and tags.get(332, 1) == 1 and tags[259] == 7)
    if 324 in tags:
        w, h = tags[322], tags[323]
        offsets, counts = tags[324], tags[325]
    else:
        w, h = image.width, tags[278]
        offsets, counts = tags[273], tags[279]
    tables = tags[347]
    check(tables.startswith(b"\xff\xd8") and tables.endswith(b"\xff\xd9"))
    source = image.tobytes()
    recovered = Image.new("CMYK", image.size)
    columns = (image.width + w - 1) // w
    check(len(offsets) == columns * ((image.height + h - 1) // h))
    for tile, (offset, count) in enumerate(zip(offsets, counts, strict=True)):
        segment = payload[offset : offset + count]
        check(segment.startswith(b"\xff\xd8"))
        # Retain the compressed data verbatim. Add just the shared tables,
        # and, for the derived controls only, a segmented ICC profile.
        jpg = segment[:2] + app2(profile) + tables[2:-2] + segment[2:]
        with Image.open(BytesIO(jpg)) as raw:
            check(raw.mode == "CMYK" and "adobe_transform" not in raw.info)
            check(raw.info.get("icc_profile", b"") == profile)
            inverted = raw.tobytes()
            size = raw.size
        Path("direct.jpg").write_bytes(jpg)
        outcome = run("./make", "coverage", "direct").stdout.decode().splitlines()
        expected = Path("inks.raw").read_bytes()
        check(expected == inverted.translate(bytes(reversed(range(256)))), "unmarked JPEG complement")
        patch = Image.frombytes("CMYK", size, expected)
        x, y = tile % columns * w, tile // columns * h
        recovered.paste(patch, (x, y))
        visible_w, visible_h = min(image.width - x, w), min(image.height - y, h)
        check(
            patch.crop((0, 0, visible_w, visible_h)).tobytes()
            == image.crop((x, y, x + visible_w, y + visible_h)).tobytes()
        )
        maximum = ""
        if profile:
            check(
                len(outcome) == 5 and outcome[0] == "CMYK" and Path("input.icc").read_bytes() == profile
            )
            use_device = tuple(map(int, str(ImageCms.core.littlecms_version).split(".")[:2])) >= (2, 18)
            maximum = 0
            for i in range(4):
                check(outcome[i + 1].split()[:2] == [str(i), "ok"])
                native = ImageCms.profileToProfile(
                    patch,
                    ImageCms.ImageCmsProfile(BytesIO(profile)),
                    ImageCms.createProfile("sRGB"),
                    renderingIntent=i,
                    outputMode="RGB",
                    flags=0x100,
                ).tobytes()
                file = "out" if use_device else "neutral"
                result = Path(f"{file}-{i}.rgb").read_bytes()
                maximum = max(maximum, max(abs(a - b) for a, b in zip(native, result, strict=True)))
            check(maximum <= 1, name, "color conversion", maximum)
        statuses = []
        for plugin in ("jpeg", "ffmpeg"):
            ref = reference("direct", "JPEG", plugin, "rgb")
            statuses.append(ref.stderr.decode().strip() if ref.returncode else "rgb")
        yield dict(
            file=name,
            tile=tile,
            encoded_width=size[0],
            encoded_height=size[1],
            visible_pixels=visible_w * visible_h,
            channels_equal=4 * visible_w * visible_h,
            coverage_sha256=sha256(expected).hexdigest(),
            default="unspecified CMYK polarity",
            inverted_complement=len(expected),
            icc_bytes=len(profile),
            intents=4 if profile else 0,
            max_delta=maximum,
            libheif_jpeg=statuses[0],
            libheif_ffmpeg=statuses[1],
        )
    check(recovered.tobytes() == source, "complete CMYK raster")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("input", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--fetch", action="store_true")
    args = p.parse_args()
    rows = [r for spec in inputs(args.input, args.fetch) for r in check_tiff(*spec)]
    print(
        "unmarked direct CMYK",
        len(rows),
        "strips or tiles",
        sum(r["visible_pixels"] for r in rows),
        "pixels",
    )
    write(args.out, "coverage", rows)
