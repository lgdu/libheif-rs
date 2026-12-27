# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-check the archived P16 results without requiring local photo fixtures."""
from collections import Counter, defaultdict
import csv
from itertools import product
from pathlib import Path
from statistics import median
import unittest


ROOT = Path(__file__).resolve().parents[2] / "docs" / "p16"


def read(name):
    with (ROOT / f"{name}.csv").open(encoding="utf8", newline="") as stream:
        return list(csv.DictReader(stream))


class ApplicationTests(unittest.TestCase):
    def test_replacement(self):
        rows = read("apps")
        self.assertEqual(len(rows), 714)
        panels = {}
        for app, count in (("magick", 351), ("vips", 341)):
            panel = [r for r in rows if r["app"] == app]
            self.assertEqual(Counter(r["set"] for r in panel), {"HEIC": 106, "AVIF": 251})
            panels[app] = {(r["set"], r["source"], r["path"]) for r in panel}
            self.assertEqual(len(panels[app]), 357)
            self.assertEqual(Counter((r["before"], r["after"]) for r in panel), {
                ("original-only", "same"): 34, ("same", "same"): count - 34,
                ("rejected", "rejected"): 356 - count, ("rust-only", "rust-only"): 1,
            })
            for row in panel:
                if row["after"] == "same":
                    self.assertGreater(int(row["original_bytes"]), 0)
                    self.assertEqual(row["original_bytes"], row["rust_bytes"])
                    self.assertRegex(row["original_sha256"], r"^[0-9a-f]{64}$")
                    self.assertEqual(row["original_sha256"], row["rust_sha256"])
        self.assertEqual(panels["magick"], panels["vips"])
        writes = read("apps-write")
        self.assertEqual(Counter((r["app"], r["format"]) for r in writes),
                         Counter(product(panels, ("avif", "heic"))))
        for row in writes:
            for key in ("sha256", "vips_raw", "magick_rgba8"):
                self.assertRegex(row[key], r"^[0-9a-f]{64}$")

    def test_auto_tiles_build_scope(self):
        rows = read("tiles")
        self.assertEqual(len(rows), 9)
        table = {(r["provider"], r["mode"]): r for r in rows}
        self.assertEqual(set(table), set(product(("upstream", "rust", "sdk"), ("on", "off", "vips"))))
        for (provider, mode), row in table.items():
            tiles = "1" if provider != "sdk" and mode != "off" else "0"
            self.assertEqual((row["cols_log2"], row["rows_log2"], row["base_q_idx"]), (tiles, tiles, "64"))
            if (provider, mode) != ("sdk", "vips"):
                source = "off" if provider == "sdk" else mode
                self.assertEqual(row["sha256"], table["upstream", source]["sha256"])
            expected = ("864", "1") if (provider, mode) == ("sdk", "on") else ("0", "0")
            self.assertEqual((row["changed_bytes"], row["max_delta"]), expected)
        for field in ("bytes", "mdat_bytes"):
            self.assertEqual(int(table["upstream", "vips"][field]) - int(table["sdk", "vips"][field]), 68)

    def test_layers(self):
        layers = read("layers-av1")
        self.assertEqual(len(layers), 29)
        self.assertEqual(len({r["file"] for r in layers}), 9)
        self.assertEqual(len({(r["file"], r["item"]) for r in layers}), 14)
        self.assertEqual(len({(r["file"], r["item"], r["layer"]) for r in layers}), 29)
        self.assertEqual({r["comparison"] for r in layers}, {"same"})
        checks = read("layers")
        self.assertEqual(Counter((r["type"], r["writer"]) for r in checks), {
            ("tili", "rust"): 16, ("tili", "upstream"): 16,
            ("pymd", "rust"): 2, ("pymd", "upstream"): 2,
            ("grid", "rust"): 2, ("pymd", "libavif"): 1,
        })
        for row in checks:
            self.assertEqual(row["result"], "same")
            self.assertGreater(int(row["yuv_bytes"]), 0)
            self.assertRegex(row["yuv_sha256"], r"^[0-9a-f]{64}$")

    def test_gain_grids(self):
        rows = read("gain")
        self.assertEqual(len(rows), 48)
        by_file = {r.pop("file"): r for r in rows}
        for base, channels, alpha, codec in product(
                ("sdr", "pq", "hlg"), (1, 3), ("", "-a"), ("avif", "heic")):
            key = f"{base}-{channels}-flat{alpha}.{codec}"
            flat = by_file.pop(key)
            self.assertEqual(flat, by_file.pop(key.replace("-flat", "-grid")))
            self.assertEqual((flat["base_size"], flat["gain_size"]), ("256x128", "128x64"))
            for name in ("base_fnv64", "gain_fnv64"):
                self.assertRegex(flat[name], r"^[0-9a-f]{16}$")
        self.assertFalse(by_file)

    def test_browser_outputs(self):
        rows = read("web-display")
        self.assertEqual(Counter(r["runtime"] for r in rows), dict.fromkeys(("node", "chromium", "firefox"), 113))
        panels = []
        for runtime in ("node", "chromium", "firefox"):
            panel = [r for r in rows if r["runtime"] == runtime]
            self.assertEqual(len({r["case"] for r in panel}), 19)
            self.assertEqual(Counter(r["status"] for r in panel),
                             {"decoded": 109, "limit": 2, "unsupported-container": 2})
            frames = {}
            for r in panel:
                if r["status"] != "decoded":
                    self.assertFalse(r["sha256"])
                    continue
                self.assertLessEqual(int(r["linear_bytes"]), int(r["memory_cap"]))
                self.assertLessEqual(int(r["width"]) * int(r["height"]) * 4, int(r["output_cap"]))
                self.assertLessEqual(int(r["max_error"]), 1)
                if not r["case"].startswith(("icc-", "nclx-")):
                    self.assertEqual(r["sha256"], r["reference_sha256"])
                frames[r["case"], r["frame"]] = (r["timestamp_us"], r["duration_us"], r["sha256"])
            self.assertEqual(len(frames), 109)
            panels.append(frames)
        self.assertEqual(panels[0], panels[1])
        self.assertEqual(panels[0], panels[2])

    def test_per_file_scores_from_every_trial(self):
        def key(r):
            return r["arch"], r["codec"].removesuffix("-control"), r["sample"], r["cpus"]

        trials = defaultdict(dict)
        for r in read("trials"):
            group = trials[key(r), r["worker"]]
            self.assertNotIn(r["trial"], group)
            group[r["trial"]] = (int(r["ns"]), int(r["kib"]))
        self.assertEqual(len(trials), 140)
        self.assertTrue(all(len(g) == 12 for g in trials.values()))
        scores = read("decode")
        self.assertEqual(Counter(r["codec"] for r in scores), {"HEIC": 36, "HEIC-control": 36, "AVIF": 16})
        self.assertEqual(len({(key(r), r["codec"]) for r in scores}), 88)
        used = set()
        for r in scores:
            worker = "same_codec" if r["codec"] == "HEIC-control" else "rust"
            for prefix, name in (("upstream", "upstream"), ("rust", worker)):
                group = key(r), name
                times, peaks = zip(*trials[group].values())
                self.assertEqual(median(times), float(r[prefix + "_ns"]))
                self.assertEqual(max(peaks), int(r[prefix + "_kib"]))
                used.add(group)
            fast = float(r["upstream_ns"]) >= 2 * float(r["rust_ns"])
            small = 10 * int(r["rust_kib"]) <= 7 * int(r["upstream_kib"])
            self.assertEqual(tuple(map(int, (r["time_ok"], r["memory_ok"], r["both_ok"]))),
                             (fast, small, fast and small))
        self.assertEqual(used, set(trials))


if __name__ == "__main__":
    unittest.main()
