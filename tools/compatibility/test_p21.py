# SPDX-License-Identifier: LGPL-3.0-or-later
"""Keep the P21 review tied to actual evidence and the two Linux panels."""
from collections import Counter
import csv
from hashlib import sha256
from itertools import product
import unittest

from catalog import ROOT

DOCS = ROOT / "docs"
P21 = DOCS / "p21"
ARCHES = ("aarch64", "x86_64")
TABLES = {"prefixes": 50, "extents": 12, "collections": 8, "runtime": 23, "tiles": 12, "icc": 56}


def read(path):
    with path.open(newline="") as file:
        return list(csv.DictReader(file))


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


class P21Review(unittest.TestCase):
    def test_review_covers_the_prior_inventory(self):
        def index(rows):
            result = {(r["模块"], r["条目"]): r for r in rows}
            self.assertEqual(len(rows), len(result))
            return result

        features = index([r for r in read(DOCS / "compatibility/features.csv")
                          if r["实现状态"] == "部分实现"])
        audit = index(read(P21 / "review.csv"))
        self.assertEqual(audit.keys(), index(read(DOCS / "p19/gaps.csv")).keys())
        self.assertEqual(audit.keys(), features.keys())
        self.assertEqual(Counter(r["复核方式"] for r in audit.values()),
                         {"原有回归": 54, "新增对照": 23, "Rust 专测": 3, "存档复核": 16})
        reports = {(r["panel"], r["file"]) for r in read(P21 / "regression.csv")}
        for key, record in audit.items():
            with self.subTest(feature=key):
                self.assertTrue(all(record.values()))
                row = features[key]
                self.assertEqual(row["上游位置"], record["上游位置"])
                self.assertIn("docs/p21/review.csv", row["本仓库证据"].split())
                proof = record["对应报告或仓库路径"]
                if proof.startswith(("docs/", "benchmarks/", "bindings/", "crates/")):
                    self.assertTrue((ROOT / proof).is_file(), proof)
                else:
                    for arch in ARCHES:
                        self.assertIn((f"reports-{arch}", proof), reports)
                if record["复核方式"] in ("新增对照", "Rust 专测"):
                    # Track the latest implementation batch separately from
                    # the original P21 evidence checked below.
                    p22 = {"Alpha 通道", "进度与取消", "JavaScript 绑定"}
                    p23 = {"多图与主图选择", "预乘 Alpha", "网格解码", "实验性平铺图",
                           "ICC 配置", "初始化与版本", "文件及回调输出", "资源限制", "编解码器发现"}
                    expected = "P23" if key[1] in p23 else "P22" if key[1] in p22 else "P21"
                    self.assertEqual(row["计划"], expected)
                    self.assertIn(record["本次核验范围"], row["Rust 对应或差距"])

    def test_native_regression(self):
        def index(folder, count):
            rows = read(folder / "regression.csv")
            by_file = {(r["panel"], r["file"]): r for r in rows}
            self.assertEqual((len(rows), len(by_file)), (count, count))
            return by_file

        previous = index(DOCS / "p20", 157)
        now = index(P21, 169)
        self.assertTrue(previous.keys() <= now.keys())
        self.assertEqual({k for k, r in now.items() if r["identical_to_p20"] == "0"},
                         {("linux-summary", "p13-rgb8.csv"), ("reports-x86_64", "c-rgb8.csv"),
                          ("reports-aarch64", "c-rgb8.csv")})
        for key, old in previous.items():
            row = now[key]
            self.assertEqual(row["rows"], old["rows"], key)
            self.assertEqual(row["identical_to_p20"], str(int(old["sha256"] == row["sha256"])), key)
        for arch in ARCHES:
            host = f"reports-{arch}"
            self.assertEqual(now[host, "c-read.csv"]["sha256"], digest(DOCS / "c-read.csv"))
            for name, count in TABLES.items():
                source = P21 / f"{name}.csv"
                row = now[host, f"p21/{name}.csv"]
                self.assertEqual(row["identical_to_p20"], "")
                self.assertEqual(row["sha256"], digest(source), (arch, name))
                self.assertEqual((len(read(source)), int(row["rows"])), (count, count))

    def test_edited_planes_and_display_probes(self):
        for row in read(P21 / "tiles.csv"):
            self.assertEqual((row["rust_planes"], row["libheif_planes"]), ("same", "same"))
            self.assertEqual(row["unchanged_packets"], "6")
            self.assertNotEqual(row["original_sha256"], row["edited_sha256"])
        observations = read(P21 / "icc.csv")
        cms = [r for r in observations if r["reference"].startswith("Little CMS ")]
        profiles = [r for r in cms if r["direction_or_format"] == "display"]
        self.assertEqual(len(profiles), 24)
        self.assertEqual(len({(r["profile"], r["intent"]) for r in profiles}), 24)
        for r in profiles:
            self.assertEqual(int(r["pixels"]), 1728)
            self.assertTrue(0 <= int(r["max_delta_rgb16"]) <= 4)
        probes = [r for r in cms if r["direction_or_format"] != "display"]
        self.assertEqual({(r["profile"], r["direction_or_format"], r["intent"]) for r in probes},
                         set(product(("xyz8", "xyz16", "lab8", "lab16"), ("in", "out"), "012")))
        for r in probes:
            self.assertEqual(int(r["pixels"]), 128)
            self.assertTrue(0 <= int(r["max_delta_rgb16"]) <= 4)
        files = [r for r in observations if r["reference"] == "libheif 1.23.7"]
        self.assertEqual({(r["profile"], r["direction_or_format"], r["preferred"]) for r in files},
                         set(product(("matrix", "xyz16"), ("avif", "heic"), ("base", "alternate"))))
        self.assertEqual(len({(r["base_fnv64"], r["gain_fnv64"]) for r in files}), 1)

    def test_local_supplements(self):
        photos = read(P21 / "icc-public.csv")
        self.assertEqual(set(range(1, 28)) - {int(r["index"]) for r in photos}, {16, 23, 24})
        self.assertEqual(sum(int(r["samples"]) for r in photos), 1572864)
        self.assertEqual(max(int(r["max_abs_rgb16"]) for r in photos), 2)
        random = read(P21 / "icc-random.csv")
        self.assertEqual({r["profile"] for r in random}, {"CineonLog_M.icc", "sRGB.icc"})
        self.assertEqual(len({r["input_sha256"] for r in random}), 1)
        self.assertEqual(sum(int(r["components"]) for r in random), 900000)
        self.assertEqual(sum(int(r["over_4"]) for r in random), 3)
        self.assertEqual(max(int(r["max_delta_rgb16"]) for r in random), 5)

    def test_rgb8_only_measurements_change(self):
        def verify(manifest, path):
            tables = {(r["panel"], r["file"]): r["sha256"] for r in read(manifest)}
            self.assertEqual(digest(path), tables["linux-summary", "p13-rgb8.csv"])
            header, *lines = path.read_bytes().splitlines(keepends=True)
            for arch in ARCHES:
                panel = header + b"".join(line for line in lines if line.startswith(arch.encode() + b","))
                self.assertEqual(sha256(panel).hexdigest(), tables[f"reports-{arch}", "c-rgb8.csv"])
            return [{k: v for k, v in r.items() if not k.endswith(("_median_ns", "_peak_kib"))}
                    for r in read(path)]

        baseline = verify(DOCS / "p20/regression.csv", P21 / "rgb8-p20.csv")
        current = verify(P21 / "regression.csv", P21 / "rgb8.csv")
        self.assertEqual(baseline, current)
