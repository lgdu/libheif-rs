#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent checks on the same public HEVC packets, including repeated returns to the first SPS."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "p221"))
from compare import capture, inputs, packet_results, presentation, write, ordered  # noqa: E402


def check(args):
    source = next(path for path in inputs(args.media, args.fetch) if path.name == "switch.mov")
    run = args.run
    subprocess.run([run / "switch", source, run], check=True, timeout=120)
    _, reference, _ = capture([run / "real", source, "-"])
    _, baseline, code = capture([run / "ref", source], args.rust)
    assert code == "end" and len(baseline) == 4
    rows = []
    for case in ("pair", "switches"):
        expected = reference * (1 if case == "pair" else 3)
        images = baseline * (1 if case == "pair" else 3)
        n = len(expected)
        for mode in ("stsd", "hev1", "hvc1"):
            for cut in ("flat", "time", "sync"):
                path = run / f"{case}-{mode}-{cut}.mp4"
                packets, frames, _ = capture([run / "real", path, "-"])
                assert len(frames) == len(packets) == n
                for i, (got, original) in enumerate(zip(frames, expected, strict=True)):
                    assert got == [25, i, i, *original[3:]], (path.name, i)
                physical, streams = packet_results(path, packets)
                (table,) = physical
                ff = presentation(path, streams, frames)
                assert ff["ffmpeg"] == ff["pts_duration_equal"] == n
                assert ff["visible_equal"] == n or (
                    mode != "hev1" and cut != "flat" and ff["visible_equal"] == n // 2
                )
                _, rust, status = capture([run / "ref", path], args.rust)
                assert status == "end" and rust == images, (path, status, len(rust))
                _, libheif, result = capture([run / "ref", path], args.reference)
                matched = ordered(images, libheif)
                assert len(matched) == len(libheif)
                gst_count = gst_equal = gst_time = gst_last = gst_provided = gst_durations = ""
                state = "not-run"
                if args.gst:
                    state, gst = json.loads(
                        subprocess.check_output(
                            ["/usr/bin/python3", HERE / "gst_player.py", path], timeout=40
                        )
                    )
                    gst_count = len(gst)
                    gst_equal = sum(
                        (a[0], a[3], a[4]) == (b[-1], b[4], b[5]) for a, b in zip(gst, frames)
                    )
                    gst_time = sum(a[1] == i * 40000000 for i, a in enumerate(gst))
                    gst_provided = sum(a[2] != 2**64 - 1 for a in gst)
                    gst_durations = sum(a[2] == 40000000 for a in gst)
                    gst_last = int(bool(gst and gst[-1][0] == frames[-1][-1]))
                    # Preserve the stsd/tfhd control even on players that
                    # ignore the switch. The opt-in stream must play through.
                    if mode == "hev1":
                        assert state == "eos" and gst_count == gst_equal == gst_time == n, path.name
                        assert gst_last == 1 and gst_durations == gst_provided
                assert table["bytes_dts_pts_sync_equal"] == table["duration_checked"] == n
                rows.append(
                    dict(
                        case=case,
                        mode=mode,
                        cut=cut,
                        frames=n,
                        packets_equal=table["bytes_dts_pts_sync_equal"],
                        durations=table["duration_checked"],
                        packet_sha256=table["packet_digest"],
                        seek_checks=n * 4,
                        rust_c=len(rust),
                        libheif_c=len(libheif),
                        libheif_status=result,
                        libheif_indices=" ".join(map(str, matched)),
                        ffmpeg_frames=ff["ffmpeg"],
                        ffmpeg_times=ff["pts_duration_equal"],
                        ffmpeg_pixels=ff["visible_equal"],
                        gst_status=state,
                        gst_frames=gst_count,
                        gst_pixels=gst_equal,
                        gst_times=gst_time,
                        gst_duration_provided=gst_provided,
                        gst_durations=gst_durations,
                        gst_last=gst_last,
                        native_sha256=hashlib.sha256(
                            "".join(f[-1] for f in frames).encode()
                        ).hexdigest(),
                    )
                )
                print(
                    case,
                    mode,
                    cut,
                    len(libheif),
                    result,
                    ff["visible_equal"],
                    state,
                    gst_count,
                    gst_equal,
                    gst_time,
                    flush=True,
                )
    write(args.report, "p232-switch", rows)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    for field in ("run", "report", "media", "rust", "reference"):
        p.add_argument("--" + field, type=Path, required=True)
    p.add_argument("--fetch", action="store_true")
    p.add_argument("--gst", action="store_true")
    import entry
    import physical

    args = p.parse_args()
    check(args)
    entry.check(args)
    physical.check(args)
