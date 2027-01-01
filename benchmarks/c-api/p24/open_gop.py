# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check display order, both lossless planes, timing and tails after CRA/IDR boundaries."""
from fractions import Fraction
from hashlib import sha256
from itertools import accumulate
import json
import subprocess
from struct import iter_unpack, unpack_from

from boxes import boxes, part

from common import ROOT, WORK, check, one, run
from gops import raw
from panels import save


def timeline(path, version, cfr):
    # Independent sample table walk. Compare presentation slots, not the
    # DTS of an earlier reference picture. No library or player timestamps.
    data = path.read_bytes()
    moov = part(data, b"moov")
    dt = [40 + (0 if cfr else i % 4) for i in range(14)]
    slots = list(accumulate(dt, initial=0))
    origins = {}
    clocks = {}
    header = ">II" if version == 0 else ">Ii"

    def table(payload):
        pairs = list(iter_unpack(header, payload[8:]))
        check(len(pairs) == unpack_from(">I", payload, 4)[0])
        return [v for count, v in pairs for _ in range(count)]

    for kind, track in boxes(moov):
        if kind != b"trak":
            continue
        tid = unpack_from(">I", part(track, b"tkhd"), 12)[0]
        mdia = part(track, b"mdia")
        check(unpack_from(">I", part(mdia, b"mdhd"), 12)[0] == 1000)
        edits = [part(p, b"elst") for k, p in boxes(track) if k == b"edts"]
        check(len(edits) == 1 - version)
        if edits:
            flags, count, duration, start, rate = unpack_from(">IIIiI", edits[0])
            check((flags, count, duration, rate) == (0, 1, slots[-1], 65536))
        origins[tid] = start if edits else 0
        clocks[tid] = []
        stbl = part(part(mdia, b"minf"), b"stbl")
        times = table(part(stbl, b"stts"))
        if times:
            ct = part(stbl, b"ctts")
            check(ct[0] == version)
            clocks[tid] = list(zip(times, table(ct), strict=True))
    check(sorted(clocks) == [1, 2])
    for tag, fragment in boxes(data):
        if tag != b"moof":
            continue
        for kind, traf in boxes(fragment):
            if kind != b"traf":
                continue
            tid = unpack_from(">I", part(traf, b"tfhd"), 4)[0]
            start = unpack_from(">Q", part(traf, b"tfdt"), 4)[0]
            check(start == sum(dt for dt, _ in clocks[tid]), tid, start)
            trun = part(traf, b"trun")
            flags, count = unpack_from(">II", trun)
            check(flags == (version << 24) | 0xf01 and len(trun) == 12 + 16 * count)
            fmt = ">I8xI" if version == 0 else ">I8xi"
            clocks[tid].extend(iter_unpack(fmt, trun[12:]))
    for tid, entries in clocks.items():
        check([d for d, _ in entries] == dt, path, tid, entries)
        pts = sorted(slots[i] + offset - origins[tid] for i, (_, offset) in enumerate(entries))
        check(pts == slots[:-1], path, tid, pts)
    return [origins[1], origins[2], len(dt) * 2]


def ffmpeg(path, lane):
    cmd = ["ffmpeg", "-v", "error", "-nostdin", "-copyts", "-threads", "1", "-i", path,
           "-map", f"0:{lane}", "-threads", "1", "-fps_mode", "passthrough",
           "-enc_time_base", "1:90000", "-f", "framehash", "-hash", "sha256", "-"]
    records = []
    for line in run(*cmd):
        if line.startswith("0,"):
            _, _, pts, duration, size, digest = map(str.strip, line.split(",")[:6])
            check(int(size) == (4096 if lane else 6144), path, line)
            records.append((digest, Fraction(int(pts), 90), Fraction(int(duration), 90)))
    return records


def observe(name, lane, cfr, frames):
    dt = [40 + (0 if cfr else i % 4) for i in range(14)]
    times = list(accumulate(dt, initial=0))
    source = raw(lane)
    step = len(source) // len(dt)
    samples = [sha256(source[i:i+step]).hexdigest() for i in range(0, len(source), step)]
    check(len(set(samples)) == len(dt), name)
    visible = [(s, times[i]) for i, s in enumerate(samples)]
    actual = [(s, t) for s, t, _ in frames]
    correct = sum(a == b for a, b in zip(visible, actual))
    durations = sum(d == actual_dt for d, (_, _, actual_dt) in zip(dt, frames))
    check(actual and [h for h, _ in actual] == samples, name, lane, len(actual), correct, actual[:2], actual[-1:])
    offsets = [at - t for (_, at), (_, t) in zip(actual, visible, strict=True)]
    if name.startswith("open-0-") or name.endswith("-flat.mp4"):
        check(actual == visible, name, lane, correct, offsets)
    # Record a presentation offset instead of normalizing the player to zero.
    return [len(frames), correct, durations, int(actual[0] == visible[0]), int(actual[-1] == visible[-1]),
            offsets[0], min(offsets), max(offsets)]


def compare(paths):
    check(len(set(paths)) == len(paths) == 32)
    for name in paths:
        path = WORK / name
        _, version, flip, clock, cut = path.stem.split("-")
        cfr = int(clock)
        up = one("upstream", "lanes", name, cfr, "unpaired")
        rs = one("rust", "lanes", name, cfr, "unpaired")
        check(rs == ["2", "13/0", "14", "14", "14", "14", "1"], name, rs)
        state, gst = json.loads(subprocess.check_output(
            ["/usr/bin/python3", ROOT / "benchmarks/sequence/gst_player.py", path], timeout=30))
        check(state == "eos", name, state)
        delivered = [(h, Fraction(t, 10**6), Fraction(d, 10**6)) for h, t, d, w, height in gst
                     if (w, height) == (64, 64)]
        row = [version, "alpha" if int(flip) else "color", "constant" if cfr else "variable", cut,
               14, 28, 13, *timeline(path, int(version), cfr), *up, *rs, *observe(name, 0, cfr, ffmpeg(path, 0)),
               *observe(name, 1, cfr, ffmpeg(path, 1)), *observe(name, 0, cfr, delivered)]
        yield row


def columns():
    fields = "ctts cra clock split sequential seeks resumed media_start alpha_start table_exact"
    for side in ("upstream", "rust"):
        fields += "".join(f" {side}_{key}" for key in "bound status frames color alpha duration tail".split())
    for side in ("ffmpeg", "ffmpeg_alpha", "gst"):
        fields += "".join(f" {side}_{key}" for key in "frames pts_pixels duration first last initial_ms min_ms max_ms".split())
    return fields


if __name__ == "__main__":
    save("open", columns(), compare(run("./gops", "--open")))
