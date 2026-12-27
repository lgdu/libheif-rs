#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check Linux job reports against the previous inventory, including optional P14.1 suites."""
from argparse import ArgumentParser
from collections import Counter
import csv
import hashlib
import io
from pathlib import Path
import re

DOCS = Path(__file__).resolve().parents[3] / "docs"
CAPTURE = {"plugin": 144, "encoder": 16, "modules": 36, "sensor": 62, "camera": 108}
WINDOW = {"alpha": 30, "nal": 15, "modules": 20}
STREAM = {"stream": 8, "drain": 40, "covers": 4}
PANELS = ("linux-summary", "reports-aarch64", "reports-x86_64")
TIMING = {"original_median_ns", "original_peak_kib", "rust_median_ns", "rust_peak_kib"}


def read(path):
    with path.open(encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def functional(rows):
    return [{k: v for k, v in r.items() if k not in TIMING} for r in rows]


def check_capture(suite, rows):
    assert len(rows) == CAPTURE[suite], (suite, len(rows))
    if suite == "plugin":
        assert Counter(r["result"] for r in rows) == {"exact": 132, "raw-resync": 12}
        for r in rows:
            assert (r["result"] == "raw-resync") == (r["mode"] == "skip")
            assert r["rust_freed"] == r["rust_opened"]
            if r["result"] == "exact":
                assert all(v == r[k.replace("original_", "rust_", 1)]
                           for k, v in r.items() if k.startswith("original_"))
    elif suite == "encoder":
        assert sum(r["error"] == "0/0" for r in rows) == 8
        for r in rows:
            assert r["starts"] == r["frees"] == "1"
            if r["mode"] in ("explicit", "implicit", "reorder"):
                assert r["packets"] == r["frames"] == "4"
                assert [v.split(".")[0] for v in r["rust"].split()] == ["40", "41", "42", "43"]
    elif suite == "modules":
        assert len({(r["writer"], r["encoder"], r["gop"], r["reader"], r["decoder"]) for r in rows}) == 36
        assert all(len(r["duration_yuv"].split()) == 8 for r in rows)
    elif suite == "sensor":
        assert Counter(r["payloads"] for r in rows) == {"exact": 42, "": 14, "RGB scope": 6}
        assert sum(r["observation"] == "rejected 4/0" for r in rows) == 14
    elif suite == "camera":
        assert Counter(r["operation"] for r in rows) == {"write": 36, "convert": 72}
        for case in {"signed", "singular", "q31", "isotropic", "uuid", "transformed"}:
            matching = [r["camera_sha256"] for r in rows if r["case"] == case]
            assert len(matching) == 18 and len(set(matching)) == 1, case


def check_stream(suite, rows):
    assert len(rows) == STREAM[suite], (suite, len(rows))
    if suite == "covers":
        assert {(r["codec"], r["policy"]) for r in rows} == {
            (c, p) for c in ("AVIF", "HEIC") for p in ("time", "sync")
        }
        for r in rows:
            assert int(r["packets"]) == int(r["matching_frames"]) == (24 if r["codec"] == "HEIC" else 95)
            assert int(r["fragments"]) == (5 if r["policy"] == "time" else 1)
            assert int(r["cover_bytes"]) > 0 and len(r["transcript_sha256"]) == 64
    elif suite == "stream":
        assert {(r["case"], r["policy"]) for r in rows} == {
            (c, p) for c in ("av1", "av1-pcm", "hevc", "hevc-pcm") for p in ("rust", "sync")
        }
        for r in rows:
            assert r["packets"] == ("23" if r["case"].endswith("-pcm") else "8")
            assert r["original_direct"] == "2/0"
            assert all(r[k] == "8" for k in ("frames", "frame_seeks", "timestamp_seeks",
                                             "ffmpeg_frames", "ffprobe_pts_dts", "original_after_export"))
    else:
        assert {(r["writer"], r["codec"], r["layout"], r["mode"]) for r in rows} == {
            (w, c, layout, mode) for w in ("original", "rust") for c in ("avif", "heic")
            for layout in ("single", "mixed") for mode in ("delayed", "drain", "reorder", "once", "resume")
        }
        for r in rows:
            assert r["end"] == "13/0" and r["opened"] == r["freed"] and int(r["opened"]) > 0
            assert r["timeline"].count(".F") == int(r["frames"]) == (3 if r["mode"] == "once" else 6)
            assert ("pause" in r["timeline"]) == (r["mode"] == "resume")


def check_window(suite, rows):
    assert len(rows) == WINDOW[suite], (suite, len(rows))
    outcomes = Counter(r["result"] for r in rows)
    if suite == "alpha":
        assert outcomes == {"exact": 16, "rejected": 12, "upstream-pts-skew": 2}, outcomes
        assert sum(int(r["plugin_comparisons"]) for r in rows) == 12
        assert sum(int(r["ffmpeg_frame_pairs"]) for r in rows) == 72
        for r in rows:
            assert r["original_frames"] == r["rust_frames"] == ("8" if r["result"] == "exact" else "0")
            if r["result"] == "upstream-pts-skew":
                assert (r["format"], r["writer"]) == ("heic", "original")
                assert "0 83 39 123" in (r["color_pts"], r["alpha_pts"])
            if r["writer"] == "rust" and r["mode"] in ("color-b", "alpha-b"):
                assert {r["color_pts"], r["alpha_pts"]} == {"0 81 40 123", "0 40 81 123"}
    elif suite == "modules":
        assert outcomes["exact"] == 12 and outcomes["reference"] + outcomes["upstream-pts-skew"] == 8
        for r in rows:
            assert r["color_bytes"] == "24576" and r["alpha_bytes"] == "16384"
            assert (r["result"] == "exact") == (r["writer"] == "rust")
            if r["mode"] == "pair":
                assert int(r["color_id"]) + int(r["alpha_id"]) == 5
            assert (r["has_alpha"] == "0") == (r["handler"] == "video" and r["writer"] == "original")
    else:
        assert outcomes == {"exact": 3, "normalized": 8, "headers-only": 4}, outcomes
        for layout, codec in {("still", "hevc"), ("sequence", "hevc"), ("sequence", "avc"), ("sequence", "vvc")}:
            cases = [r for r in rows if (r["layout"], r["codec"]) == (layout, codec)]
            assert len(cases) == (3 if layout == "still" else 4)
            assert len({r["plugin_sha256"] for r in cases}) == 1
            assert len({r["ffmpeg_y_sha256"] for r in cases}) == 1
            assert bool(cases[0]["ffmpeg_y_sha256"]) == (codec != "vvc")


def verify(root, capture=False, stream=False, window=False):
    base = "p141c" if window else "p141b" if stream else "p141" if capture else "p140"
    suites = WINDOW if window else STREAM if stream else CAPTURE if capture else {}
    prefix = "p141d-" if window else "p141c-" if stream else "p141b-"
    previous = {(r["panel"], r["file"]): r for r in read(DOCS / base / "regression.csv")}
    merged = {name: [] for name in suites}
    rgb = read(DOCS / "p13-rgb8.csv")
    output = io.StringIO()
    writer = csv.writer(output, lineterminator="\n")
    writer.writerow(["panel", "file", "rows", "sha256", f"identical_to_{base}"])
    seen = set()
    for panel in PANELS:
        folder = root / panel
        for path in sorted(folder.rglob("*.csv")):
            name = str(path.relative_to(folder))
            key = panel, name
            rows = read(path)
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            if suites and name.startswith(prefix):
                arch = panel.removeprefix("reports-")
                suite = path.stem.removeprefix(prefix)
                assert arch in ("aarch64", "x86_64") and suite in merged
                (check_window if window else check_stream if stream else check_capture)(suite, rows)
                assert all(row.get("arch", arch) == arch for row in rows)
                merged[suite].extend({"arch": arch, **row} for row in rows)
                writer.writerow([panel, name, len(rows), digest, "new"])
                continue
            before = previous[key]
            assert len(rows) == int(before["rows"]), key
            same = digest == before["sha256"]
            if window and key == ("linux-summary", "p13-native.csv"):
                # Two NAL tests, independent Alpha ordering and a retained
                # input lifetime check are new. Pin every other cell.
                baseline = read(DOCS / "p13-native.csv")
                assert all(row["rust_tests"] == "40" for row in baseline)
                assert rows == [dict(row, rust_tests="44") for row in baseline]
            elif name in {"p13-rgb8.csv", "c-rgb8.csv"}:
                baseline = rgb if panel == "linux-summary" else [
                    r for r in rgb if panel == "reports-" + r["arch"]
                ]
                assert functional(rows) == functional(baseline), key
            else:
                assert same, f"Review new results for {key}"
            writer.writerow([panel, name, len(rows), digest, int(same)])
            seen.add(key)
        if panel == "linux-summary":
            continue
        for name in ["c-read.csv", "p13-installed.csv"]:
            states = Counter((r["set"], r["result"]) for r in read(folder / name))
            assert states == {
                ("HEIC", "exact"): 103, ("HEIC", "both-rejected"): 3,
                ("AVIF", "exact"): 247, ("AVIF", "both-rejected"): 3, ("AVIF", "only-rust"): 1,
            }, (panel, name, states)
        frames = Counter((r["codec"], r["comparison"]) for r in read(folder / "c-sequences-public.csv"))
        assert frames == {("HEIC", "exact"): 24, ("AVIF", "exact"): 95}
        tests = (folder / "p141-tests.txt").read_text()
        totals = re.findall(r"test result: ok\. (\d+) passed; 0 failed; 0 ignored;", tests)
        assert sorted(map(int, totals)) == [3, 6, 8, 10], (panel, totals)
        encoded = read(folder / "c-encode.csv") + read(folder / "c-encode-public.csv")
        assert len(encoded) == 58 and all(r["same_file"] == r["same_pixels"] == "1" for r in encoded)
        if stream or window:
            tests = (folder / "p141c-tests.txt").read_text()
            totals = re.findall(r"test result: ok\. (\d+) passed; 0 failed; 0 ignored;", tests)
            assert sorted(map(int, totals)) == [5, 7, 7, 9], (panel, totals)
        if window:
            assert "test result: ok. 44 passed; 0 failed; 0 ignored;" in (folder / "capi.txt").read_text()
            tests = (folder / "p141d-tests.txt").read_text()
            assert "test result: ok. 7 passed; 0 failed; 0 ignored;" in tests
        print(panel, "357 inputs, 119 frames, 58 encodes,", 62 if window else 55 if stream else 27, "sequence tests")
    assert seen == set(previous), set(previous) - seen
    results = {"regression.csv": output.getvalue()}
    for name, rows in merged.items():
        assert len(rows) == 2 * suites[name]
        left, right = ([{k: v for k, v in r.items() if k != "arch"}
                        for r in rows if r["arch"] == arch] for arch in ("aarch64", "x86_64"))
        assert left == right, f"Review cross-platform differences for {name}"
        table = io.StringIO()
        csv_rows = csv.DictWriter(table, fieldnames=list(rows[0]), lineterminator="\n")
        csv_rows.writeheader()
        csv_rows.writerows(rows)
        results[name + ".csv"] = table.getvalue()
    return results


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="Contains " + ", ".join(PANELS))
    parser.add_argument("--check", action="store_true", help="Compare the exact archived run, including timings")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--window", action="store_true", help="P14.1 batch four, bounded packets, Alpha and NAL")
    group.add_argument("--stream", action="store_true", help="P14.1 batch three, segmented input and drain")
    group.add_argument("--capture", action="store_true", help="P14.1 batch two, including five plugin/capture reports")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Assertions must be enabled")
    folder = DOCS / ("p141d" if args.window else "p141c" if args.stream else "p141b" if args.capture else "p141")
    for name, data in verify(args.root, args.capture, args.stream, args.window).items():
        path = folder / name
        if args.check:
            if data != path.read_text():
                raise SystemExit(f"The run differs from {path}")
        else:
            folder.mkdir(exist_ok=True)
            path.write_text(data)
