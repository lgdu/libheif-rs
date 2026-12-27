# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run via stream.sh. Compare identical C clients on fragmented and flat media."""
import csv
import json
import os
from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "c-api"))
from p135 import switch_codec, boxes, box, word  # noqa: E402


def run(*args, provider=None):
    env = dict(os.environ)
    if provider:
        env["LD_LIBRARY_PATH"] = str(Path(provider).resolve()) + ":" + env.get("LD_LIBRARY_PATH", "")
    result = subprocess.run(args, env=env, capture_output=True, timeout=90)
    if result.returncode:
        raise RuntimeError((args, result.returncode, result.stderr.decode(errors="replace")[-1200:]))
    return result


def client(provider, path, mode="yuv"):
    res = run("./client", path, mode, provider=provider)
    line = res.stderr.decode().splitlines()[-1]
    fields = dict(re.findall(r"(\w+)=(\S+)", line))
    if mode == "yuv" and fields["count"] == "8":
        assert list(map(int, line.split("tracks=")[0].split())) == [20, 40, 60, 40, 20, 60, 40, 40]
    return fields, res.stdout


def plugin(provider, *args):
    return run("./plugin", Path(provider, "libheif.so.1").resolve(), *args, provider=provider).stdout


def probes():
    for stem in ("hevc", "av1", "hevc-pcm", "av1-pcm"):
        flat = stem + ".flat.mp4"
        expected = Path(stem + ".yuv").read_bytes()
        original, pixels = client("original", flat)
        assert pixels == expected
        raw = client("original", flat, "raw")
        for policy in ("rust", "sync"):
            path = f"{stem}.{policy}.mp4"
            if policy == "sync":
                run("./interop", "sync", flat, path)
            run("./interop", stem, path)
            result, rejected = client("original", path)
            assert not rejected and result["end"] == "2/0" and result["count"] == "0"
            assert client("rust", path) == (original, pixels)
            assert client("rust", path, "raw") == raw
            assert client("original", path + ".export.mp4") == (original, pixels)
            assert client("original", path + ".export.mp4", "raw") == raw
            # Older ffmpeg builds lack mp4 PCM support. Decode video only.
            ff = run("ffmpeg", "-nostdin", "-v", "error", "-i", path, "-map", "0:v:0",
                     "-fps_mode", "passthrough", "-f", "rawvideo", "-").stdout
            assert ff == pixels
            pts = json.loads(run("ffprobe", "-v", "error", "-select_streams", "v:0",
                                 "-show_entries", "packet=pts,dts", "-of", "json", path).stdout)
            assert [(p["pts"], p["dts"]) for p in pts["packets"]] == [(n, n) for n in [0,20,60,120,160,180,240,280]]
            yield [stem, policy, 23 if stem.endswith("pcm") else 8, 8, 8, 8, 8, 8, result["end"], 8]


def align_chunks(src):
    """Match the plugin's configuration boundaries without changing any sample.

    libheif submits parameter sets at chunk starts. A one-sample trun thus
    needs a one-sample chunk in the flat oracle for byte-identical callbacks.
    """
    def rewrite(k, v):
        if k == b"trak" and b"pict" not in v:
            return box(k, v)
        if k in (b"moov", b"trak", b"mdia", b"minf"):
            return box(k, b"".join(rewrite(*b) for b in boxes(v)))
        if k != b"stbl":
            return box(k, v)
        table = dict(boxes(v))
        if table[b"stco"][4:8] == word(3):
            return box(k, v)
        assert table[b"stco"][4:8] == word(1) and table[b"stsz"][8:12] == word(3)
        start = int.from_bytes(table[b"stco"][8:], "big")
        p = start + int.from_bytes(table[b"stsz"][12:16], "big")
        q = p + int.from_bytes(table[b"stsz"][16:20], "big")
        table[b"stco"] = b"".join(map(word, [0, 3, start, p, q]))
        table[b"stsc"] = b"".join(map(word, [0, 1, 1, 1, 1]))
        return box(k, b"".join(box(key, value) for key, value in table.items()))

    movie, = [rewrite(k, v) for k, v in boxes(src) if k == b"moov"]
    return b"".join(box(b"free", bytes(len(v))) if k == b"moov" else box(k, v)
                    for k, v in boxes(src)) + movie


def delayed():
    for writer in ("original", "rust"):
        files = {}
        for fmt in ("avif", "heic"):
            plugin(writer, "write", "source.mp4", fmt, "3", "2")
            files[fmt] = Path("source.mp4").read_bytes()
        for fmt, payload in files.items():
            other = files["avif" if fmt == "heic" else "heic"]
            for layout, data in (("single", payload), ("mixed", switch_codec(payload, other, False))):
                Path("flat.mp4").write_bytes(data)
                Path("aligned.mp4").write_bytes(align_chunks(data))
                run("./interop", "plugin", "flat.mp4", "frag.mp4")
                for mode in ("delayed", "drain", "reorder", "once", "resume"):
                    baseline = plugin("original", mode, "flat.mp4")
                    expected = plugin("original", mode, "aligned.mp4")
                    assert baseline.rsplit(b",", 1)[0] == expected.rsplit(b",", 1)[0]
                    actual = plugin("rust", mode, "frag.mp4")
                    assert expected == actual, (writer, fmt, layout, mode, expected, actual)
                    fields = actual.decode().strip().split(",")
                    assert fields[1] == ("3" if mode == "once" else "6") and fields[2] == "13/0"
                    assert fields[3] == fields[7]
                    yield [writer, fmt, layout, mode, fields[0], fields[1], fields[2], fields[3], fields[7]]


def save(name, header, cases):
    with open(f"../p141c-{name}.csv", "w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow(header.split())
        out.writerows(cases)


run("./interop")
save("stream", "case policy packets frames frame_seeks timestamp_seeks ffmpeg_frames ffprobe_pts_dts original_direct original_after_export", probes())
save("drain", "writer codec layout mode timeline frames end opened freed", delayed())
