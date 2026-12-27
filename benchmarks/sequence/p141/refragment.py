#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check remuxed AAC access units and preroll with fresh FFmpeg processes."""

import argparse
import csv
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from independent import FFMPEG, build
from reverse import ENCODERS, LAYOUTS, ROOT, run

FIELDS = ("ffmpeg codec source_layout video_packets aac_packets "
          "pcm_bytes independent_aac_restarts")
# No musical material. PNS is disabled to avoid decoder-specific random
# noise states when comparing the window against continuous AAC-LC output.
AUDIO = ("-f", "lavfi", "-i", "anoisesrc=sample_rate=48000:seed=23:amplitude=0.1")
AAC = ("-ac", "1", "-c:a", "aac", "-aac_pns", "0", "-b:a", "96k")
PACKET = 1024 * 2  # one AAC-LC packet decoded to mono s16


def adts(folder, name):
    return run(folder, *FFMPEG, "-ignore_editlist", "1", "-i", name, "-map", "0:a:0",
               "-c", "copy", "-f", "adts", "-")


def decode(folder, data):
    (folder / "window.aac").write_bytes(data)
    return run(folder, *FFMPEG, "-f", "aac", "-i", "window.aac", "-f", "s16le", "-")


def packets(folder, name):
    entries = json.loads(run(folder, "ffprobe", "-v", "error", "-of", "json",
                             "-ignore_editlist", "1", "-show_entries",
                             "packet=stream_index,pts,dts,size,flags", name))["packets"]
    return [[(p["pts"], p["dts"], p["size"], "K" in p["flags"])
             for p in entries if p["stream_index"] == i] for i in (0, 1)]


def exercise(folder, probe, codec, flags, version):
    name = "source.mp4"
    layout = ("-movflags", flags) if flags else ()
    run(folder, *FFMPEG, "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=6", *AUDIO,
        "-t", "2", *ENCODERS[codec], "-g", "6", *AAC, *layout, name)
    windows = run(folder, probe, name).splitlines()
    before = packets(folder, name)
    if before != packets(folder, "recut.mp4"):
        raise ValueError(f"{codec} {flags}: physical packet timings differ")
    video, audio = map(len, before)
    data = adts(folder, name)
    if data != adts(folder, "recut.mp4"):
        raise ValueError(f"{codec} {flags}: AAC packets differ")
    offsets = [0]
    while offsets[-1] < len(data):
        pos = offsets[-1]
        size = int.from_bytes(data[pos + 3:pos + 6], "big") >> 5 & 0x1fff
        if size <= 7:
            raise ValueError("invalid ADTS frame")
        offsets.append(pos + size)
    original = decode(folder, data)
    if (video, audio, offsets[-1], len(offsets), len(original)) != (12, 95, len(data), 96, 95 * PACKET):
        raise ValueError("unexpected source")
    if not flags and not windows:
        raise ValueError("missing AAC recovery group")
    for line in windows:
        first, start = map(int, line.split())
        if start - first != 1:
            raise ValueError("expected one packet of AAC preroll")
        end = min(start + 3, audio)
        fresh = decode(folder, data[offsets[first]:offsets[end]])
        if fresh[PACKET:] != original[start * PACKET:end * PACKET]:
            raise ValueError(f"{codec} {flags}: AAC restart at packet {start} differs")
    return [version, codec, flags or "flat", video, audio, len(original), len(windows)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=ROOT / "target/p141f")
    parser.add_argument("--check", type=Path)
    args = parser.parse_args()
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    probe = build(work, Path(__file__).resolve().with_suffix(".rs"))
    version = run(work, "ffmpeg", "-version").decode().split()[2]
    rows = []
    for codec in ENCODERS:
        for flags in ("", *LAYOUTS[:2]):
            with TemporaryDirectory(dir=work) as tmp:
                rows.append(exercise(Path(tmp), probe, codec, flags, version))
    output = work / "refragment.csv"
    with output.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(FIELDS.split())
        writer.writerows(rows)
    if args.check and output.read_bytes() != args.check.read_bytes():
        raise ValueError(f"results differ from {args.check}")
    print(f"{output}: {sum(row[-1] for row in rows)} matching AAC restarts")


if __name__ == "__main__":
    main()
