#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare unedited samples, player timeline and negative-rate input independently."""

import argparse
import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import struct
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "c-api"))
from p134_tracks import boxes, box, word  # noqa: E402
from p141d_alpha import streams, check_ffmpeg  # noqa: E402

DURATIONS = [40, 20, 60, 40, 20, 60]
ORDER = [1, 2, 5, 4, 3, 1, 2, 5]


def call(*cmd, lib=None):
    env = os.environ.copy()
    if lib:
        env["LD_LIBRARY_PATH"] = str(lib) + ":" + env.get("LD_LIBRARY_PATH", "")
    result = subprocess.run(cmd, capture_output=True, env=env, timeout=60)
    if result.returncode:
        raise RuntimeError(f"{cmd}: {result.returncode} {result.stderr[-350:]}")
    return result


def probe(data, role):
    return (
        bytes(4096)
        if data == 0 and role == 1
        else bytes(
            16 + (13 * n + n // 64 + 29 * data + 71 * role) % 220 for n in range(4096 if role else 6144)
        )
    )


def physical(path, lib, ids, order, durations):
    report = call("./ref", path, lib=lib).stdout
    assert report.count(b"end 13/0 ") == 3, (path, report[-140:])
    assert report.count(b"packet ") == 3 * len(order)
    main, alpha, depth = ids
    refs = f"track {main} 90000 0: 1:{min(alpha, depth)}, 2:{min(alpha, depth)},{max(alpha, depth)}, 2:{min(alpha, depth)},{max(alpha, depth)},"
    assert refs.encode() in report, path
    assert report.count(f" to={main} ".encode()) == 2
    for role, id_ in enumerate(ids):
        c = call("./ref", path, str(id_), lib=lib)
        assert c.stderr.decode().split()[-len(order) - 1 :] == [str(90 * i) for i in durations] + [
            "end=13/0"
        ], (path, role, c.stderr[-180:])
        assert c.stdout == b"".join(probe(index, role) for index in order), (path, role)
    return report


def export(codec, gap, audio, libs, gst):
    stem = f"{codec}-{gap}-{audio}"
    source = stem + ".source"
    fragment = stem + ".fragmented"
    ids = [901, 73, 2]
    a, b = [physical(source, lib, ids, range(6), DURATIONS) for lib in libs]
    assert a == b == physical(fragment, libs[1], ids, range(6), DURATIONS)
    assert call("./ref", fragment, lib=libs[0]).stdout == b"read 2/0\n"
    for filled in [False, True] if gap else [False]:
        path = stem + (".filled.mp4" if filled else ".mp4")
        order = [1, 2, 0, 5, 4, 3, 1, 2, 0, 5] if filled else ORDER
        durations = [20 if n == 0 else DURATIONS[n] for n in order]
        durations[-1] = 30
        ref, rs = [physical(path, lib, [1, 2, 3], order, durations) for lib in libs]
        assert ref == rs
        expected = [probe(index, 0) for index in order]
        ff = call(
            "ffmpeg",
            "-v",
            "error",
            "-nostdin",
            "-threads",
            "1",
            "-i",
            path,
            "-map",
            "0:v:0",
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-",
        ).stdout
        assert len(ff) % 6144 == 0
        clean = ff == b"".join(expected)
        if not clean:
            # Keep native demuxer behavior visible. The unedited packets must
            # still be correct, as must the caller-selected gap-frame export.
            assert gap and not filled, path
            raw = call(
                "ffmpeg",
                "-v",
                "error",
                "-ignore_editlist",
                "1",
                "-threads",
                "1",
                "-i",
                path,
                "-map",
                "0:v:0",
                "-fps_mode",
                "passthrough",
                "-f",
                "rawvideo",
                "-",
            ).stdout
            assert raw == b"".join(expected)
        gf = ""
        if gst:
            status, frames = json.loads(
                call("/usr/bin/python3", HERE.parent / "gst_player.py", path).stdout
            )
            assert status == "eos" and len(frames) == len(order), (path, status, len(frames))
            at = 0
            for i, (image, frame) in enumerate(zip(expected, frames, strict=True)):
                if not filled and i in [2, 7]:
                    at += gap
                assert frame[0] == sha256(image).hexdigest() and frame[1] == at * 1000000, (
                    path,
                    i,
                    frame,
                    at,
                )
                at += durations[i]
            assert at == 310 + 2 * gap
            gf = len(frames)
        yield (
            codec,
            gap,
            audio,
            int(filled),
            310 + 2 * gap,
            len(order),
            sha256(ref).hexdigest(),
            "2/0",
            "exact",
            "exact",
            len(ff) // 6144,
            "exact" if clean else "edit-list",
            gf,
        )


def runs(data, distance):
    # Replace each trun by one trun per packet and declare a local audio roll
    # group. Relocate all data offsets relative to the moof, including tracks
    # that share the same mdat. The original movie contains no side tables.
    def make(extra):
        out = b""
        for kind, payload in boxes(data):
            if kind != b"traf":
                out += box(kind, payload)
                continue
            lane = b""
            for name, content in boxes(payload):
                if name == b"tfhd":
                    flags, id_, _ = struct.unpack(">III", content)
                    assert flags == 0x020002
                if name != b"trun":
                    lane += box(name, content)
                    continue
                flags, n, offset = struct.unpack_from(">III", content)
                assert flags == 0x701 and len(content) == 12 + 12 * n
                for i in range(n):
                    record = content[12 + 12 * i : 24 + 12 * i]
                    lane += box(name, word(flags) + word(1) + word(offset + extra) + record)
                    offset += int.from_bytes(record[4:8], "big")
                if id_ == 11:
                    lane += box(
                        b"sgpd",
                        word(1 << 24) + b"roll" + word(2) + word(1) + struct.pack(">h", distance),
                    )
                    lane += box(b"sbgp", word(0) + b"roll" + word(1) + word(n) + word(0x10001))
            out += box(kind, lane)
        return out

    return make(len(make(0)) - len(data))


def fragments(codec):
    rebuilt = bytearray()
    count = 0
    for name, data in boxes(Path(codec + ".split").read_bytes()):
        if name == b"moof":
            count += 1
            data = runs(data, -count)
        rebuilt.extend(box(name, data))
    assert count == 2
    path = Path(codec + ".runs.mp4")
    path.write_bytes(rebuilt)
    physical = [tuple(map(int, line.split())) for line in call("./check", path).stdout.splitlines()]
    ff = json.loads(
        call(
            "ffprobe",
            "-v",
            "error",
            "-ignore_editlist",
            "1",
            "-show_packets",
            "-show_entries",
            "packet=stream_index,dts,pts,size,pos,duration",
            "-of",
            "json",
            path,
        ).stdout
    )
    seen = sorted(ff["packets"], key=lambda p: (p["stream_index"], p["dts"]))
    assert len(physical) == len(seen) == 34
    explicit = missing = nominal = derived = 0
    for i, (r, p) in enumerate(zip(physical, seen, strict=True)):
        lane, pts, dts, dt, offset, n = r
        assert [lane, pts, dts, offset, n] == [
            int(p[k]) for k in ("stream_index", "pts", "dts", "pos", "size")
        ], (r, p)
        if i + 1 < len(seen) and seen[i + 1]["stream_index"] == lane:
            assert int(seen[i + 1]["dts"]) - dts == dt
            derived += 1
        if "duration" not in p:
            missing += 1
        elif int(p["duration"]) != dt:
            nominal += 1
        else:
            explicit += 1
    return codec, count, len(seen), derived, explicit, missing, nominal


def delayed(libs):
    for codec in ["avif", "heic"]:
        for mode in ["color-late", "alpha-late"] + (
            ["color-b-cfr", "alpha-b-cfr"] if codec == "heic" else []
        ):
            color, yuv = streams(Path("."), codec, False, mode.startswith("color-b"))
            alpha, mask = streams(Path("."), codec, True, mode.startswith("alpha-b"))
            expected = (
                b"".join(
                    yuv[i * 6144 : (i + 1) * 6144] + mask[i * 4096 : (i + 1) * 4096] for i in range(4)
                )
                * 2
            )
            for writer, lib in zip(["original", "rust"], libs, strict=True):
                file = Path(f"{codec}-{writer}-{mode}.mp4")

                def plugin(base, action, path):
                    return call(
                        "./plugin", base / "libheif.so.1", action, codec, color, alpha, path, lib=base
                    ).stdout

                row = plugin(lib, mode, file).decode().strip().split(",")
                assert len(row) == 8 and row[1] == row[4] == "4" and row[-2:] == ["2", "0/0"]
                assert int(row[2]) > int(row[0]) and int(row[5]) > int(row[3])
                fragment = file.with_suffix(".fragments")
                call("./check", file, fragment)
                pts, skew = check_ffmpeg(file, codec, writer, mode, (yuv, mask))
                assert not skew
                read = "read-cfr" if mode.endswith("-cfr") else "read"
                for reader in libs:
                    assert plugin(reader, read, file) == expected
                assert plugin(libs[1], read, fragment) == expected
                yield (
                    codec,
                    writer,
                    mode,
                    *row[:6],
                    *pts,
                    3,
                    1,
                    len(expected) // 10240,
                    sha256(expected).hexdigest(),
                )


def write(path, fields, rows):
    with path.open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(fields.split())
        writer.writerows(rows)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("upstream", type=Path)
    ap.add_argument("rust", type=Path)
    ap.add_argument("output", type=Path)
    ap.add_argument("--gst", action="store_true")
    args = ap.parse_args()
    libs = (args.upstream.resolve(), args.rust.resolve())
    assert not (libs[0] / "libheif.so.1").samefile(libs[1] / "libheif.so.1")
    args.output.mkdir(exist_ok=True, parents=True)
    write(
        args.output / "delayed.csv",
        "codec writer mode color_delay color_packets color_drains alpha_delay alpha_packets alpha_drains color_pts alpha_pts first last frames decoded_sha256",
        delayed(libs),
    )
    write(
        args.output / "runs.csv",
        "codec moofs packets dts_intervals explicit_duration missing_duration differing_duration",
        [fragments(c) for c in ["av1", "hevc"]],
    )
    write(
        args.output / "players.csv",
        "codec gap_ms audio fill duration_ms frames reference_sha256 original_fragment rust_fragment c_planes ffmpeg_frames ffmpeg gst_pts_pixels",
        (
            row
            for c in ["av1", "hevc"]
            for gap in [0, 20]
            for audio in [0, 1]
            for row in export(c, gap, audio, libs, args.gst)
        ),
    )
