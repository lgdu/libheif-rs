# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recalculate P14–P19 snapshots from public CSVs without access to either runner."""
from collections import defaultdict
import csv
from pathlib import Path
from statistics import geometric_mean, median
from tempfile import TemporaryDirectory
import unittest

import p175_report
import p185_report

from p13_report import AVIF, INPUTS, LABELS, SINGLE
from perf import SDK_SHA256, SDK_VERSION

RESULTS = Path(__file__).resolve().parents[2] / "docs" / "p14"
P19 = RESULTS.parent / "p19" / "perf"
SNAPSHOTS = {RESULTS / "initial": "0e469a0116eedec3de71d04bd14225aa32535671",
             RESULTS: "f47f946af14edf129ced9c5abe647258fb9f272b",
             RESULTS.parent / "p15": "afbe1209cfe39ea89db559ff98fda3b382cab795",
             RESULTS.parent / "p16": "9d89b256792248cae60a8b6ab99a76a29b9f35f8",
             RESULTS.parent / "p17": "cf574041586b26b6df52bedfc3a16c4df4e5f78d",
             RESULTS.parent / "p18": "a7ed5365054ffe8af2c448f411e3424ba3d4e781",
             P19: "845a78e24b471170880407c582eb818a9d723b9f"}


def records(folder, name):
    with (folder / (name + ".csv")).open(newline="") as stream:
        return list(csv.DictReader(stream))


class PublishedScores(unittest.TestCase):
    def test_scores(self):
        images = {}
        for folder, commit in SNAPSHOTS.items():
            builds = records(folder, "builds")
            self.assertEqual(sorted(b["arch"] for b in builds), sorted(SDK_SHA256))
            for b in builds:
                self.assertEqual((b["commit"], b["sdk"], b["rust_de265"]),
                                 (commit, SDK_VERSION, SDK_SHA256[b["arch"]]))
            samples = defaultdict(dict)
            for r in records(folder, "trials"):
                key = r["arch"], r["codec"], r["sample"], int(r["cpus"]), r["worker"]
                trial = int(r["trial"])
                self.assertNotIn(trial, samples[key])
                samples[key][trial] = int(r["ns"]), int(r["kib"])
            self.assertEqual(len(samples), 140)
            for pairs in samples.values():
                self.assertEqual(set(pairs), set(range(1, 13)))
                self.assertTrue(all(min(p) > 0 for p in pairs.values()))

            expected = {(a, c, LABELS.get(label, label), n) for a in SDK_SHA256 for label in INPUTS
                        for n in ((1,) if label in SINGLE else (1, 2))
                        for c in (("AVIF",) if label in AVIF else ("HEIC", "HEIC-control"))}
            totals = defaultdict(list)
            for r in records(folder, "decode"):
                a, c, label, n = r["arch"], r["codec"], r["sample"], int(r["cpus"])
                expected.remove((a, c, label, n))
                identity = tuple(r[k] for k in ("bits", "width", "height", "rgb_sha256"))
                self.assertEqual(images.setdefault(label, identity), identity)
                for worker, prefix in (("upstream", "upstream"), ("same_codec" if c == "HEIC-control"
                                        else "rust", "rust")):
                    pairs = samples[a, c.split("-")[0], label, n, worker].values()
                    self.assertEqual(float(r[prefix + "_ns"]), median(t for t, m in pairs))
                    self.assertEqual(int(r[prefix + "_kib"]), max(m for t, m in pairs))
                speed = float(r["upstream_ns"]) / float(r["rust_ns"])
                remaining = int(r["rust_kib"]) / int(r["upstream_kib"])
                self.assertEqual((r["speedup"], r["saved_percent"]),
                                 (f"{speed:.5f}", f"{100 * (1 - remaining):.4f}"))
                flags = speed >= 2, remaining <= 0.7, speed >= 2 and remaining <= 0.7
                self.assertEqual(tuple(int(r[k]) for k in ("time_ok", "memory_ok", "both_ok")), flags)
                totals[a, c, n].append((speed, remaining, *flags))
            self.assertFalse(expected)
            for r in records(folder, "decode-summary"):
                data = totals.pop((r["arch"], r["codec"], int(r["cpus"])))
                speed, remaining, *flags = zip(*data)
                self.assertEqual(int(r["n"]), len(data))
                self.assertEqual(r["speedup"], f"{geometric_mean(speed):.3f}")
                self.assertEqual(r["saved_percent"], f"{100 * (1 - geometric_mean(remaining)):.2f}")
                self.assertEqual([int(r[k]) for k in ("time_ok", "memory_ok", "both_ok")],
                                 [sum(col) for col in flags])
            self.assertFalse(totals)

    def test_worker_cpu(self):
        for folder in SNAPSHOTS:
            groups = defaultdict(list)
            for r in records(folder, "parallel-raw"):
                wall, cpu, caller, helpers = (int(r[k + "_ns"]) for k in ("wall", "cpu", "caller", "helpers"))
                self.assertEqual(cpu, caller + helpers)
                self.assertEqual(cpu / wall, float(r["cpu_over_wall"]))
                groups[r["arch"], r["sample"]].append(r)
            self.assertEqual(set(groups), {(a, label) for a in SDK_SHA256 for label in AVIF})
            for r in records(folder, "parallel"):
                rows = groups.pop((r["arch"], r["sample"]))
                self.assertEqual(sorted(int(p["trial"]) for p in rows), list(range(1, 13)))
                for field in set(r) - {"arch", "sample"}:
                    self.assertEqual(float(r[field]), median(float(p[field]) for p in rows))
            self.assertFalse(groups)

    def test_p17_latency_and_control_groups(self):
        self.verify_latency(RESULTS.parent / "p17", False)

    def test_p18_latency_and_control_groups(self):
        self.verify_latency(RESULTS.parent / "p18", True)

    def test_p19_latency_and_control_groups(self):
        self.verify_latency(P19, False, p19=True)

    def verify_latency(self, folder, p18, p19=False):
        rows = records(folder, "latency-trials")
        self.assertEqual(len(rows), 1296 if p18 or p19 else 864)
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = self.per_arch(root, rows, "latency")
            if p19:
                split = records(folder, "split-trials")
                self.assertEqual(len(split), 800)
                self.per_arch(root, split, "split")
            p175_report.latency(files, root, SNAPSHOTS[folder], p18, p19)
            (root / "decode.csv").write_bytes((folder / "decode.csv").read_bytes())
            p175_report.controls(root)
            if p19:
                self.assertEqual(records(root, "split"), records(folder, "split"))
            for table in ("latency", "native-paths"):
                self.assertEqual(records(root, table), records(folder, table))
            with self.assertRaises(ValueError):
                p175_report.latency([files[0], files[0]], root, SNAPSHOTS[folder], p18, p19)
            with self.assertRaises(ValueError):
                p175_report.latency(files, root, "0" * 40, p18, p19)

    @staticmethod
    def per_arch(root, rows, name="grid"):
        files = []
        for arch in p175_report.ARCHES:
            (root / arch).mkdir(exist_ok=True)
            files.append(root / arch / (name + ".csv"))
            with files[-1].open("w") as f:
                writer = csv.DictWriter(f, fieldnames=list(rows[0]))
                writer.writeheader()
                writer.writerows(r for r in rows if r["arch"] == arch)
        return files

    def test_p18_grid_diagnostics(self):
        self.verify_grid(RESULTS.parent / "p18")

    def test_p19_grid_diagnostics(self):
        self.verify_grid(P19)

    def verify_grid(self, folder):
        rows = records(folder, "grid-trials")
        self.assertEqual(len(rows), 192)
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("decode.csv", "builds.csv"):
                (root / name).write_bytes((folder / name).read_bytes())
            files = self.per_arch(root, rows)
            p185_report.summarize(files, root)
            for name in ("grid-trials", "grid-stages"):
                self.assertEqual(records(folder, name), records(root, name))
            with self.assertRaises(ValueError):
                p185_report.summarize([files[0], files[0]], root)
            rows[0]["rgb_sha256"] = "0" * 64
            with self.assertRaises(ValueError):
                p185_report.summarize(self.per_arch(root, rows), root)
