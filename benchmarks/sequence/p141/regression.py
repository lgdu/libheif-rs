#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check Linux job reports against the previous inventory, plus the optional P14.1 capture suite."""
from argparse import ArgumentParser
from collections import Counter
import csv
import hashlib
import io
from pathlib import Path
import re

DOCS = Path(__file__).resolve().parents[3] / "docs"
CAPTURE = {"plugin": 144, "encoder": 16, "modules": 36, "sensor": 62, "camera": 108}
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


def verify(root, capture=False):
    base = "p141" if capture else "p140"
    previous = {(r["panel"], r["file"]): r for r in read(DOCS / base / "regression.csv")}
    merged = {name: [] for name in CAPTURE} if capture else {}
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
            if capture and name.startswith("p141b-"):
                arch = panel.removeprefix("reports-")
                suite = path.stem.removeprefix("p141b-")
                assert arch in ("aarch64", "x86_64") and suite in merged
                check_capture(suite, rows)
                assert all(row.get("arch", arch) == arch for row in rows)
                merged[suite].extend({"arch": arch, **row} for row in rows)
                writer.writerow([panel, name, len(rows), digest, "new"])
                continue
            before = previous[key]
            assert len(rows) == int(before["rows"]), key
            same = digest == before["sha256"]
            if name in {"p13-rgb8.csv", "c-rgb8.csv"}:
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
        print(panel, "357 inputs, 119 frames, 27 sequence tests")
    assert seen == set(previous), set(previous) - seen
    results = {"regression.csv": output.getvalue()}
    for name, rows in merged.items():
        assert len(rows) == 2 * CAPTURE[name]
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
    parser.add_argument("--capture", action="store_true", help="P14.1 batch two, including five plugin/capture reports")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Assertions must be enabled")
    folder = DOCS / ("p141b" if args.capture else "p141")
    for name, data in verify(args.root, args.capture).items():
        path = folder / name
        if args.check:
            if data != path.read_text():
                raise SystemExit(f"The run differs from {path}")
        else:
            folder.mkdir(exist_ok=True)
            path.write_text(data)
