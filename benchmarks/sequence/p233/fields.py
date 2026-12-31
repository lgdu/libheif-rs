#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Conformance streams: real paired fields, B-frame delay and mixed PAFF."""

from pathlib import Path
from io import BytesIO
from hashlib import sha256
import argparse
import csv
import json
import re
import subprocess
from measure import check, reference, run, write

HERE = Path(__file__).resolve().parent
FATE = "https://fate-suite.ffmpeg.org/h264-conformance/"


def source(row, root, fetch):
    name = row["case"]
    check(re.fullmatch(r"[A-Za-z0-9_]+\.[A-Za-z0-9]+", name))
    path = root / name
    if not path.exists() and fetch:
        data = run(
            "curl",
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-filesize",
            "2097152",
            "--max-time",
            "30",
            "--retry",
            "2",
            FATE + name,
        ).stdout
        check(sha256(data).hexdigest() == row["sha256"], name)
        path.write_bytes(data)
    check(sha256(path.read_bytes()).hexdigest() == row["sha256"], name)
    return path


def probe(path, entry):
    data = run(
        "ffprobe",
        "-v",
        "error",
        "-threads",
        "1",
        "-f",
        "h264",
        "-show_entries",
        entry,
        "-of",
        "json",
        path,
    )
    check(not data.stderr, path, data.stderr[:120])
    return json.loads(data.stdout)[entry.split("=")[0] + "s"]


def prepare(path, count):
    frames = probe(path, "frame=width,height,pkt_pos,pix_fmt,pict_type,interlaced_frame,top_field_first")
    check(len(frames) == count)
    raw = path.read_bytes()
    sps, pps = {}, {}
    words = []
    units = []
    for packet in probe(path, "packet=pos,size"):
        start, n = int(packet["pos"]), int(packet["size"])
        parts = []
        for nal in re.split(rb"\x00\x00+\x01", raw[start : start + n]):
            nal = nal.rstrip(b"\0")
            if not nal:
                continue
            kind = nal[0] & 31
            if kind == 7:
                sps[nal] = None
            elif kind == 8:
                pps[nal] = None
            parts.append(nal)
        check(any(nal[0] & 31 in (1, 5) for nal in parts))
        units.append(parts)
        words.append(start)
    check(len(sps) == 1 and 1 <= len(pps) <= 255)

    def prefixed(nal):
        return len(nal).to_bytes(2, "big") + nal

    seq = next(iter(sps))
    # Parameter sets with equal numeric IDs must remain on their own access
    # units. Collect just the initial definition of every ID for avcC.
    initial = {}
    for param in pps:
        bits = "".join(f"{value:08b}" for value in param[1:5])
        n = bits.index("1")
        key = int(bits[: 2 * n + 1], 2) - 1
        initial.setdefault(key, param)
    inline = len(initial) != len(pps)
    Path("entry.txt").write_text("avc3" if inline else "avc1")
    config = (
        b"\1"
        + seq[1:4]
        + b"\xff\xe1"
        + prefixed(seq)
        + bytes([len(initial)])
        + b"".join(map(prefixed, initial.values()))
    )
    if seq[1] == 100:
        config += b"\xfd\xf8\xf8\0"
    Path("source.avcc").write_bytes(config)
    # FFmpeg assigns each reconstructed picture the first packet's offset.
    # The next picture in decode order bounds this group, independent of PTS.
    order = {int(f["pkt_pos"]): i for i, f in enumerate(frames)}
    starts = [i for i, x in enumerate(words) if x in order] + [len(words)]
    check(len(starts) == len(frames) + 1 and starts[0] == 0)
    groups = {order[words[a]]: (a, b - a) for a, b in zip(starts, starts[1:])}

    def encode(parts):
        return b"".join(len(b).to_bytes(4, "big") + b for b in parts)

    for i, parts in enumerate(units):
        Path(f"unit-{i}").write_bytes(encode(b for b in parts if inline or b[0] & 31 not in (7, 8)))
    first = [b for u in units[: starts[1]] for b in u]
    check(all(b in initial.values() for b in first if b[0] & 31 == 8))
    Path("start.au").write_bytes(encode(b for b in first if b[0] & 31 not in (7, 8)))
    display = 0
    chunks = []
    lines = []
    w, h = frames[0]["width"], frames[0]["height"]
    for i, f in enumerate(frames):
        check((f["width"], f["height"], f["pix_fmt"]) == (w, h, "yuv420p"))
        a, n = groups[i]
        check(n in (1, 2))
        temporal = 0 if not f["interlaced_frame"] else 2 - f["top_field_first"]
        lines.append((a, n, i, display, temporal))
        display += n
        chunks.append(n)
    Path("units.txt").write_text("".join(" ".join(map(str, row)) + "\n" for row in sorted(lines)))
    return w, h, chunks, sum(f["pict_type"] == "B" for f in frames), len(pps), inline


def decode(path, raw):
    args = ["ffmpeg", "-loglevel", "error", "-threads", "1"]
    if raw:
        args += ["-f", "h264"]
    result = run(
        *args, "-i", path, "-pix_fmt", "yuv420p", "-fps_mode", "passthrough", "-f", "rawvideo", "-"
    )
    check(not result.stderr, path, result.stderr[:300])
    return result.stdout


def split(image, w, h, n):
    if n == 1:
        return [image]
    planes = []
    for start, stride, rows in ((0, w, h), (w * h, w // 2, h // 2), (w * h * 5 // 4, w // 2, h // 2)):
        planes.append([image[start + i * stride : start + (i + 1) * stride] for i in range(rows)])
    return [b"".join(row for plane in planes for row in plane[j::2]) for j in range(2)]


def original(name, expected, base, *opts):
    data = BytesIO(run("./reference", name, *opts, env_key="AVC").stdout)
    n, exact, whole = 0, 0, 0
    while True:
        line = data.readline().decode().strip()
        if not line.startswith("image "):
            return n, exact, whole, line or "limit"
        scale, duration, w, h, bits = map(int, line[6:].split())
        check(scale == 50 and bits == 8)
        picture = data.read(w * h * 3 // 2)
        exact += int(
            n < len(expected) and picture == expected[n] and duration * len(base[0]) == 2 * len(picture)
        )
        whole += int(n < len(base) and picture == base[n])
        n += 1


def stream(row, path, switches=None):
    w, h, chunks, bframes, pps, inline = prepare(path, int(row["frames"]))
    stride = w * h * 3 // 2
    raw = decode(path, True)
    check(len(raw) == len(chunks) * stride)
    full = [raw[i : i + stride] for i in range(0, len(raw), stride)]
    idr_rank = int(Path("units.txt").read_text().splitlines()[0].split()[2])
    for mode in ("pair", "split"):
        n, width, height, pairs, seeks = map(int, run("./make", "fields", mode).stdout.split())
        check((width, height, pairs) == (w, h, chunks.count(2)))
        if mode == "pair":
            check(Path("start.raw").read_bytes() == full[idr_rank])
            still = reference("start", "AVC", "ffmpeg", "raw")
            upstream = (
                still.stderr.decode().strip()
                if still.returncode
                else "exact"
                if still.stdout == full[idr_rank]
                else "different"
            )
        expected = (
            full
            if mode == "pair"
            else [q for k, im in zip(chunks, full, strict=True) for q in split(im, w, h, k)]
        )
        check(n == len(expected))
        pixels = b"".join(expected)
        check(Path(mode + ".raw").read_bytes() == pixels * 2, path.name, mode)
        name = mode + ".mp4"
        mp4 = decode(name, False)
        check(len(mp4) == len(raw), name, len(mp4), len(raw))
        player = sum(mp4[i * stride : (i + 1) * stride] == p for i, p in enumerate(full))
        check(player == len(chunks), path.name, mode, "FFmpeg MP4", player)
        check(upstream == "exact", path.name, mode, "libheif primary", upstream)
        pictures, exact, whole, state = original(name, expected, full, "native")
        default = original(name, expected, full)
        print(path.name, mode, pairs, n, player, pictures, exact, whole, state, upstream, flush=True)
        if mode == "split" and switches is not None:
            n_pairs, fields, seeks_at_change = map(int, run("./make", "fields", "switch").stdout.split())
            check(n_pairs == pairs and fields == n and seeks_at_change == 28)
            for storage in ("flat", "fragments"):
                target = f"fields-{storage}.mp4"
                decoded = decode(target, False)
                check(decoded == raw * 2, path.name, storage)
                count, same, woven, status = original(target, expected * 2, full * 2, "native")
                switches.append(dict(file=path.name, storage=storage, entry="avc3" if inline else "avc1",
                                     samples=2*n, seeks=seeks_at_change//2, fields=pairs,
                                     rejected=2*pairs if storage == "flat" else 0,
                                     ffmpeg_frames=len(full)*2, libheif=count, timed=same,
                                     woven=woven, status=status, sha256=sha256(decoded).hexdigest()))
        yield dict(
            file=path.name,
            storage=mode,
            idr_rank=idr_rank,
            entry="avc3" if inline else "avc1",
            width=w,
            height=h,
            pps=pps,
            b_frames=bframes,
            frames=len(chunks),
            pairs=pairs,
            samples=n,
            loop_exact=2 * n,
            seeks_exact=seeks,
            ffmpeg_mp4=player,
            libheif_output=pictures,
            libheif_timed_exact=exact,
            libheif_woven_exact=whole,
            libheif_stop=state,
            libheif_still=upstream,
            libheif_420_output=default[0],
            libheif_420_woven=default[2],
            libheif_420_stop=default[3],
            sha256=sha256(pixels).hexdigest(),
        )


def rows(root, fetch, switches=None):
    with (HERE / "fields.csv").open() as f:
        cases = list(csv.DictReader(f))
    check(len(cases) == len({c["sha256"] for c in cases}) == 17)
    root.mkdir(exist_ok=True, parents=True)
    for row in cases:
        try:
            yield from stream(row, source(row, root, fetch), switches)
        except (ValueError, subprocess.TimeoutExpired) as e:
            raise ValueError(row["case"], e) from e


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("input", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--fetch", action="store_true")
    p.add_argument("--switches", type=Path)
    args = p.parse_args()
    changes = [] if args.switches else None
    write(args.out, "fields", rows(args.input, args.fetch, changes))
    if changes is not None:
        check(len(changes) == 34)
        args.switches.mkdir(exist_ok=True, parents=True)
        with (args.switches / "p24-fields.csv").open("w", newline="") as out:
            writer = csv.DictWriter(out, fieldnames=list(changes[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(changes)
