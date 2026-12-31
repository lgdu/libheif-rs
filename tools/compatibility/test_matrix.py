# SPDX-License-Identifier: LGPL-3.0-or-later
"""Regression checks for the release-specific inventory and review rules."""
from collections import Counter
import csv
from dataclasses import astuple, replace
from hashlib import sha256
from io import StringIO
from itertools import product
import json
from pathlib import Path
import tempfile
import unittest

from review import historical_features
from catalog import COLUMNS, DEST, ROOT, VERSION, source_files
from matrix import HERE, apply_status, assemble, outputs, render_html, validate


class MatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = source_files(ROOT / f"target/libheif-bench/libheif-{VERSION}.tar.gz")
        cls.tables = assemble(cls.data)
        cls.api_at_p135 = apply_status(cls.tables, HERE / "status.tsv", direct=False)
        # The P10–P13 tests below check the original independent Rust
        # ports. C++ Catch2 execution against the ABI is a separate claim.
        cls.ports = cls.tables
        cls.tables = assemble(cls.data)
        apply_status(cls.tables, HERE / "status.tsv", latest=False)
        cls.latest = assemble(cls.data)
        apply_status(cls.latest, HERE / "status.tsv")

    def test_p20_sharp_linkage_and_transparent_grids(self):
        def read(name):
            with (ROOT / "docs/p20" / name).open() as f:
                return list(csv.DictReader(f))

        for suffix, accepted, samples in (("", 642250, 121544792), ("-sharp", 697270, 128889128)):
            rows = read(f"edges{suffix}.csv")
            keys = ("width", "height", "pattern", "strict", "up", "down", "bits")
            self.assertEqual(len(rows), 7 * 2 * 7 * 3)
            self.assertEqual(len({tuple(row[k] for k in keys) for row in rows}), len(rows))
            self.assertEqual({int(r["bits"]) for r in rows}, {8, 10, 12})
            self.assertEqual([sum(int(r[k]) for r in rows) for k in
                              ("pairs", "common", "partial", "samples", "different")],
                             [112 * 112 * 7 * 14, accepted, 26580, samples, 0])
            self.assertTrue(all(r["common"] == r["exact"] and int(r["partial"]) <= int(r["common"])
                                and r["alpha_delta"] == r["max_delta"] == "0" for r in rows))
            native = read(f"edges{suffix}-native-aarch64.csv")
            for ref, arm in zip(rows, native, strict=True):
                fields = (*keys, "pairs", "common", "partial", "extensions", "samples", "alpha_delta")
                self.assertEqual([ref[k] for k in fields], [arm[k] for k in fields])
                self.assertLessEqual(int(arm["max_delta"]), {"8": 1, "10": 4, "12": 17}[arm["bits"]])
            self.assertEqual((sum(int(r["common"]) - int(r["exact"]) for r in native),
                              sum(int(r["different"]) for r in native)),
                             (1272, 2872) if suffix else (1306, 2981))
        filters = read("c-filters-sharp.csv")
        self.assertEqual(Counter(r["result"] for r in filters), {"exact": 544, "both-rejected": 32})
        self.assertTrue(all(r["original_sha256"] == r["rust_sha256"] for r in filters
                            if r["result"] == "exact"))
        for filename, size in (("c-encode-sharp.csv", 36), ("c-encode-public-sharp.csv", 16)):
            rows = read(filename)
            self.assertEqual(Counter(r["codec"] for r in rows), {"heic": size // 2, "avif": size // 2})
            # Encoder versions can change the file. Hold input and settings
            # fixed across builds and check each against its own reference.
            inputs = ("codec", "source", "path", "format", "width", "height", "quality", "input_sha256")
            for local, hosted in zip(rows, read("hosted/" + filename), strict=True):
                self.assertEqual([local[k] for k in inputs], [hosted[k] for k in inputs])
                for row in (local, hosted):
                    with self.subTest(file=filename, path=row["path"], codec=row["codec"]):
                        for k in ("file_sha256", "decoded_sha256", "bytes", "mdat_bytes",
                                  "psnr", "max", "alpha_psnr", "alpha_max"):
                            self.assertEqual(row["original_"+k], row["rust_"+k])
                        self.assertGreater(int(row["rust_mdat_bytes"]), 0)
                        self.assertGreater(int(row["rust_bytes"]), int(row["rust_mdat_bytes"]))
                        self.assertEqual(row["delta_bytes"], "0")
                        for k in ("same_file", "same_mdat", "same_pixels"):
                            self.assertEqual(row[k], "1")
                        for k in ("c_cross_read", "cpp_cross_read", "callback"):
                            self.assertEqual(row[k], "exact")
        grids = read("p202-grid.csv")
        self.assertEqual(len({row["sample"] for row in grids}), 36)
        self.assertEqual(sum(int(row["identical_reads"]) for row in grids), 180)
        icc = read("p202-icc.csv")
        self.assertEqual(len(icc), 8)
        self.assertEqual(len({r["icc_sha256"] for r in icc}), 2)
        self.assertEqual(len({r["rgba_sha256"] for r in icc}), 4)
        for a, b in zip(icc[:4], icc[4:], strict=True):
            self.assertEqual((a.pop("format"), b.pop("format")), ("avif", "heic"))
            self.assertEqual(a, b)
        self.assertEqual([r["kind"] for r in icc[:4]], ["iovl", "iovl", "coded", "iden"])
        self.assertEqual({(r["arch"], r["stable_exports"]) for r in read("offline.csv")},
                         {("aarch64", "466"), ("x86_64", "466")})
        for table, name in (("features", "色度转换选项"), ("features", "独立图块"),
                            ("features", "ICC 配置"), ("features", "叠加图"),
                            ("features", "动态插件"), ("features", "AVIF ISO 增益图封装"),
                            ("features", "AVIF 解码"), ("features", "HEIC 解码"),
                            ("config", "BUILD_SHARED_LIBS"), ("config", "WITH_LIBSHARPYUV"),
                            ("api", "heif_color_conversion_options_set_defaults")):
            row, = [r for r in self.latest[table] if r.name == name]
            expected = {"独立图块": "P21", "ICC 配置": "P23", "AVIF ISO 增益图封装": "P22",
                        "叠加图": "P23", "动态插件": "P24", "色度转换选项": "P24"}
            self.assertEqual(row.phase, expected.get(name, "P20"))
            self.assertIn("docs/p20.zh-CN.md", row.evidence.split())

    def test_p20_renditions_and_repeat_builds(self):
        def read(name):
            with (ROOT / "docs/p20" / name).open() as f:
                return list(csv.DictReader(f))

        cards = read("display-cards.csv")
        self.assertEqual(len(cards), 6)
        self.assertEqual({r["file"] for r in cards}, {f"card-{name}.{ext}" for ext in ("heic", "avif")
                                                     for name in ("zero", "base", "active")})
        for r in cards:
            base = r["file"].startswith("card-base.")
            self.assertEqual(r["preferred"], "base" if base else "alternate")
            self.assertEqual(r["strict_libavif"], ("base" if base else "base+gain")
                             if r["file"].endswith(".avif") else "")
            self.assertEqual((r["base"], r["gain"]), ("768x512", "384x256"))
            self.assertEqual((r["base_vs_libheif"], r["gain_vs_libheif"]), ("equal", "equal"))
        files = read("presentation.csv")
        self.assertEqual(len(files), 16)
        self.assertEqual(len({r["file"] for r in files}), 16)
        for a, b in zip(files[:8], files[8:], strict=True):
            name = a.pop("file").removesuffix(".avif")
            self.assertEqual(b.pop("file"), name + ".heic")
            self.assertEqual(a.pop("strict_libavif"), "base" if name.endswith("-base") else "base+gain")
            self.assertEqual(b.pop("strict_libavif"), "")
            # A padded HEVC primary carries an extra Grid item for its visible area.
            if name.startswith("flat-"):
                self.assertEqual((a.pop("tone_id"), b.pop("tone_id")), ("3", "4"))
            self.assertEqual(a, b)
            self.assertEqual(a["preferred"], "base" if name.endswith("-base") else "alternate")
            self.assertEqual(a["icc"], "alternate" if name in ("pq", "hlg") else "base")
            self.assertEqual({a["icc"], a["clli_mdcv"]}, {"base", "alternate"})
        sets = [read(name) for name in ("offline.csv", "distribution/offline.csv", "distribution/default-sdk.csv")]
        for panel in sets:
            self.assertEqual([r["arch"] for r in panel], ["aarch64", "x86_64"])
        for old, current, release in zip(*sets, strict=True):
            self.assertEqual(current["commit"], release["commit"])
            self.assertNotEqual(old["commit"], current["commit"])
            for key in ("inputs_sha256", "installed_sha256", "lock_sha256", "image_id", "stable_exports"):
                self.assertEqual(old[key], current[key])
            self.assertNotEqual(release["archive"], current["tar_sha256"])
            self.assertNotEqual(release["shared"], current["library_sha256"])
            for key in ("archive", "shared", "static", "decoder", "discovery", "inputs", "manifest"):
                self.assertRegex(release[key], r"^[0-9a-f]{64}$")
            record = ROOT / "docs/p20/distribution" / f"{release['arch']}-discovery.sha256"
            self.assertEqual(record.read_text().split(), [release["discovery"], "target/release/libheif.so"])
        for name in ("linux", "native"):
            self.assertEqual({r["commit"] for r in read(f"distribution/{name}.csv")},
                             {r["commit"] for r in sets[2]})
        self.assertEqual([tuple(map(int, r.values())) for r in read("distribution/plugins.csv")],
                         [(i, 16, 8, 32, 32, 64) for i in (0, 1)])

    def test_p20_hdr_display_and_stored_coordinates(self):
        def read(name):
            with (ROOT / "docs/p20" / name).open() as f:
                return list(csv.DictReader(f))

        apple = read("apple.csv")
        self.assertEqual(len(apple), 19)
        self.assertEqual(apple[0]["layout"], "opaque")
        self.assertEqual({r["layout"] for r in apple[1:]},
                         {f"{t}-{d}-{p}" for t, d, p in product(
                             ("all", "coded-base", "coded-gain"), (8, 10, 12), (0, 1))})
        self.assertTrue(all(r["headroom"] == "4.5" and int(r["max_rgb16_delta"]) <= 1 for r in apple))
        self.assertEqual(len({r["gain_y8_sha256"] for r in apple}), 1)
        for group in zip(apple[1:7], apple[7:13], apple[13:], strict=True):
            self.assertEqual(len({(r["rgba8_sha256"], r["alpha_depth"], r["prem"]) for r in group}), 1)
        pq = read("pq.csv")
        layouts = ("flat", "base", "gain", "base+gain", "alpha", "base+alpha", "gain+alpha", "all")
        self.assertEqual([(r["alpha"], r["transformed"], r["stops"]) for r in pq],
                         list(product(("straight", "prem"), layouts, ("0", "1", "3"))))
        self.assertEqual(len({(r["base_rgba10"], r["gain_rgba10"]) for r in pq}), 1)
        for r in pq:
            differs = r["transformed"] != "flat" and (r["transformed"], r["stops"]) != ("gain", "3")
            self.assertEqual(int(r["different_renders"]), int(differs))
            for mode in ("display", "stored"):
                self.assertEqual(r[mode + "_alpha_max"], "0")
                self.assertLessEqual(int(r[mode + "_rgb_max"]), 1)
        features = {row.name: row for row in self.latest["features"]}
        for name, proof in (("HEIC Apple 增益图解码", "docs/p20/apple.csv"),
                            ("AVIF ISO HDR 合成", "docs/p20/pq.csv"),
                            ("网格解码", "crates/native/grid/scalar.rs")):
            self.assertEqual(features[name].phase, "P24" if name == "网格解码" else "P23")
            self.assertIn(proof, features[name].evidence.split())

    def test_p20_layer_grids_and_native_abis(self):
        with (ROOT / "docs/p20/layers.csv").open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 15)
        self.assertEqual(len({r["file"] for r in rows}), 15)
        self.assertEqual(sum(r["source"] == "libavif corpus" for r in rows), 4)
        for label in ("edge", "rotate", "crop", "inline"):
            pair = [r for r in rows if r["file"] in (label + ".heic", label + ".avif")]
            self.assertEqual(len(pair), 2)
            self.assertEqual({r["map"] for r in pair}, {"ISO"})
            self.assertEqual(len({(r["base"], r["gain"]) for r in pair}), 1)
        self.assertEqual({r["file"] for r in rows if r["map"] == "Apple"},
                         {"apple-edge.heic", "apple-crop.heic", "apple-rotate.heic"})
        for row in rows:
            width = 64 if row["map"] == "Apple" else 16
            for key in ("base", "gain"):
                self.assertRegex(row[key], r"^[0-9a-f]{%d}$" % width)
        with (ROOT / "docs/p20/distribution/native.csv").open() as f:
            builds = list(csv.DictReader(f))
        self.assertEqual(sorted(r["platform"] for r in builds), ["macos-arm64", "windows-x86_64-gnu"])
        with (ROOT / "docs/p20/distribution/linux.csv").open() as f:
            linux = list(csv.DictReader(f))
        self.assertEqual(sorted(r["arch"] for r in linux), ["aarch64", "x86_64"])
        builds.extend(linux)
        self.assertEqual(len({r["commit"] for r in builds}), 1)
        with (ROOT / "docs/p20/distribution/abi.csv").open() as f:
            providers = list(csv.DictReader(f))
        self.assertEqual(len(providers), 8)
        for build in builds:
            name = build.get("platform") or f"linux-{build['arch']}-gnu"
            pair = [r for r in providers if name in r["package"]]
            self.assertEqual(sorted(r["linkage"] for r in pair), ["shared", "static"])
            for r in pair:
                self.assertEqual(r["public_symbols"], "466")
                self.assertEqual(r["bytes"], build[r["linkage"] + "_bytes"])
                self.assertRegex(r["sha256"], r"^[0-9a-f]{64}$")
                if r["linkage"] == "static":
                    self.assertEqual(r["file"], "lib/libheif.a")
            self.assertRegex(build["commit"], r"^[0-9a-f]{40}$")
            self.assertRegex(build["sha256"], r"^[0-9a-f]{64}$")
            for k in ("files", "shared_bytes", "static_bytes"):
                self.assertGreater(int(build[k]), 0)
        features = {row.name: row for row in self.latest["features"]}
        for name in ("网格编码", "独立图块"):
            self.assertIn("docs/p20/layers.csv", features[name].evidence.split())
        self.assertIn("docs/p20/distribution/native.csv", features["动态插件"].evidence.split())

    def test_p20_rgb10_gain_textures(self):
        with (ROOT / "docs/p20/rgb10.csv").open() as f:
            rows = {row["file"]: row for row in csv.DictReader(f)}
        self.assertEqual(len(rows), 45)
        self.assertEqual(sum(k.endswith(".heic") for k in rows), 11)
        self.assertEqual(sum(r["libavif"] == "planes exact" for r in rows.values()), 17)
        self.assertEqual(sum(r["libavif"] == "rotation differs" for r in rows.values()), 1)
        self.assertEqual(sum(r["libavif"] == "alpha depth differs" for r in rows.values()), 16)
        self.assertEqual(rows["strict-two-axes-grid.avif"]["gain"], "18x264")
        self.assertEqual(rows["strict-edge-ratios-flat.avif"]["gain"], "288x17")
        for name, row in rows.items():
            digest = row["gain_rgba10_fnv64"]
            self.assertRegex(digest, r"^[0-9a-f]{16}$")
            if "-grid." in name:
                self.assertEqual(digest, rows[name.replace("-grid.", "-flat.")]["gain_rgba10_fnv64"])
            if name.startswith("strict-"):
                self.assertEqual(digest, rows[name.removeprefix("strict-")]["gain_rgba10_fnv64"])
        features = {row.name: row for row in self.latest["features"]}
        for name in ("AVIF ISO 增益图封装", "AVIF ISO 增益图解码", "AVIF ISO HDR 合成"):
            self.assertNotIn("仅支持独立等大增益图", features[name].gap)
            self.assertNotIn("缺逐块追加", features[name].gap)
            self.assertIn("docs/p20/rgb10.csv", features[name].evidence.split())

    def test_p20_hdr_performance_separates_controls_and_full_decode(self):
        def read(name):
            with (ROOT / "docs/p20/perf" / f"hdr-{name}.csv").open() as f:
                return list(csv.DictReader(f))

        primary, cross = read("decode"), read("grid-cross")
        self.assertEqual((len(primary), len(cross)), (102, 18))
        with (ROOT / "benchmarks/avif-gain/p20_hdr_controls.csv").open() as f:
            signatures = {r["file_sha256"]: (r["layers_sha256"], r["full_sha256"]) for r in csv.DictReader(f)}
        self.assertEqual(len(signatures), 20)
        groups = Counter()
        for row in primary + cross:
            key = (row["runner"], row["arch"], row["file_sha256"], row["cpus"])
            groups[key] += 1
            self.assertEqual(signatures[row["file_sha256"]], (row["layers_sha256"], row["full_sha256"]))
            self.assertGreaterEqual(float(row["reference_self_ns"]), 2 * float(row["rust_self_ns"]))
            self.assertGreaterEqual(7 * int(row["reference_kib"]), 10 * int(row["rust_kib"]))
            self.assertEqual([row[k] for k in ("self_ok", "memory_ok", "both_ok")], ["1"] * 3)
        self.assertEqual(groups, Counter(
            (runner, arch, digest, cpus)
            for runner, arch in (("hosted", "x86_64"), ("hosted", "aarch64"), ("self-hosted", "aarch64"))
            for digest in signatures for cpus in ("1", "4" if arch == "x86_64" else "2")))
        self.assertTrue(any(float(r["overall_speedup"]) < 2 for r in primary))
        features = {row.name: row for row in self.latest["features"]}
        for name in ("AVIF ISO 增益图解码", "AVIF ISO HDR 合成"):
            for table in ("decode", "grid-cross", "builds", "trials"):
                self.assertIn(f"docs/p20/perf/hdr-{table}.csv", features[name].evidence.split())
        self.assertIn("decode_preferred_iso_rgba", (ROOT / "crates/heif-avif/src/lib.rs").read_text())

    def test_p20_web_monochrome_and_bounded_repetition(self):
        def read(name):
            with (ROOT / "docs/p20" / name).open() as f:
                return list(csv.DictReader(f))

        feature, = [r for r in self.latest["features"] if r.name == "WebCodecs"]
        self.assertEqual(feature.phase, "P22")
        self.assertIn("docs/p20/web-passes.csv", feature.evidence.split())
        self.assertIn("docs/p219/display.csv", feature.evidence.split())
        cases = read("web-monochrome.csv")
        self.assertEqual(len(cases), 81)
        self.assertEqual(len({(r["runtime"], r["source"], r["path"], r["preference"]) for r in cases}), 81)
        self.assertEqual(Counter((r["claim"], r["actual"]) for r in cases if r["chroma"] == "400"),
                         {("unsupported", "unsupported"): 48, ("supported", "decode"): 24})
        self.assertEqual(Counter(r["backend"] for r in cases), {"wasm": 78, "webcodecs": 3})
        for r in cases:
            if r["backend"] == "wasm":
                self.assertEqual((r["format"], r["frames"]), ("RGBA", "0"))
                self.assertEqual(r["output_sha256"], r["reference_rgba_sha256"])
            else:
                self.assertEqual((r["chroma"], r["actual"], r["frames"]), ("420", "decoded", "1"))
        results = read("web-passes.csv")
        changes = read("web-linear.csv")
        self.assertEqual((len(results), len(changes)), (204, 24))
        by_case = {}
        for runtime in ("node", "chromium", "firefox"):
            memory = [r for r in changes if r["runtime"] == runtime]
            self.assertEqual({(r["case"], int(r["frame"])) for r in memory},
                             {(c, i) for c in ("switch", "switch-prem-fragmented") for i in (12, 13)}
                             | {("edits-prem", i) for i in range(17, 21)})
            self.assertTrue(all(int(r["p19_linear_bytes"]) - int(r["linear_bytes"]) == 65536
                                for r in memory))
            rows = {r["case"]: (r["status"], int(r["frames"]), r["timeline_and_rgba_sha256"])
                    for r in results if r["runtime"] == runtime}
            self.assertEqual(Counter(v[0] for v in rows.values()), {"decoded": 56, "limit": 12})
            self.assertEqual(sum(v[1] for v in rows.values()), 2400)
            for name, outcome in rows.items():
                if outcome[0] == "limit":
                    self.assertEqual(outcome[1:], (0, sha256(b"").hexdigest()))
                elif not name.endswith("-chunks"):
                    self.assertEqual(outcome, rows[name+"-chunks"])
            if by_case:
                self.assertEqual(rows, by_case)
            by_case = rows

    def test_p19_coverage_and_replay(self):
        def read(name):
            with (ROOT / "docs/p19" / name).open() as f:
                return list(csv.DictReader(f))

        gaps = read("gaps.csv")
        self.assertEqual([(r["模块"], r["条目"]) for r in gaps],
                         historical_features())
        self.assertTrue(all((ROOT / r["证据路径"]).is_file() and r["下一项测试"] for r in gaps))
        for suffix, total in (("", 14578560), ("-sharp", 15161472)):
            probes = read(f"patterns{suffix}.csv")
            self.assertEqual(sum(int(r["samples"]) for r in probes), total)
            self.assertEqual(len({(r["pattern"], r["operation"], r["bits"]) for r in probes}), 28)
            self.assertTrue(all(r["operation"] == "layout" or r["preserved"] == "0" for r in probes))
        for suffix, states, samples in (("", 216, 624), ("-sharp", 214, 618)):
            separate = read(f"patterns{suffix}.csv")
            native = read(f"patterns-native-arm{suffix}.csv")
            self.assertEqual(len(native), len(separate))
            self.assertEqual(sum(int(r["pairs"]) - int(r["exact"]) for r in native), states)
            self.assertEqual(sum(int(r["different"]) for r in native), samples)
            for ref, r in zip(separate, native, strict=True):
                if ref == r:
                    continue
                for k in ("pattern", "bits", "operation", "pairs", "samples", "preserved"):
                    self.assertEqual(ref[k], r[k])
                self.assertEqual((r["pattern"], r["bits"], r["max_delta"], r["alpha_delta"]),
                                 ("gradient", "12", "1", "0"))
                self.assertIn(r["operation"], ("matrix", "matrix+sampling", "rgb-yuv"))
        grid = read("grid.csv")
        self.assertEqual(Counter(r["format"] for r in grid), {"heic": 16, "avif": 16})
        self.assertTrue(all(r["libheif_vs_rust"] == "same" for r in grid))
        self.assertEqual(Counter(r["writer"] for r in read("grid-third.csv")), {"libheif": 10, "rust": 10})
        for r in read("distribution/offline.csv"):
            self.assertEqual(r["stable_exports"], "466")
            arch = r["arch"]
            rows = read(f"distribution/{arch}-plugins.csv")
            self.assertEqual([v["discovery"] for v in rows], ["0", "1"])
            for v in rows:
                self.assertEqual((v["init"], v["cleanup"], v["sessions"], v["workers"]), ("32", "32", "64", "8"))
            for name, column in (("packages.lock", "lock"), ("inputs.sha256", "inputs"), ("installed.txt", "installed")):
                data = (ROOT / f"docs/p19/distribution/{arch}-{name}").read_bytes()
                self.assertEqual(sha256(data).hexdigest(), r[column + "_sha256"])
        frames = read("web-intervals.csv")
        self.assertEqual(Counter(r["runtime"] for r in frames), {"node": 208, "chromium": 208, "firefox": 208})
        for r in frames:
            if r["case"].startswith("mpet-"):
                self.assertLessEqual(int(r["max_error"]), 1)
            else:
                self.assertEqual(r["reference_sha256"], r["sha256"])
        self.assertEqual(Counter(r["outcome"] for r in read("web-native-memory.csv")), {"decoded": 1, "probe-only": 2})

    def test_p20_public_panels(self):
        folder = ROOT / "docs/p20"
        with (folder / "regression.csv").open() as f:
            reports = list(csv.DictReader(f))
        with (ROOT / "docs/p19/regression.csv").open() as f:
            previous = {(r["panel"], r["file"]): r for r in csv.DictReader(f)}
        extra = {"apple": 19, "c-encode-public-sharp": 16, "c-encode-sharp": 36,
                 "c-filters-sharp": 576, "display-cards": 6, "layers": 15, "p202-grid": 36,
                 "p202-icc": 8, "pq": 48, "presentation": 16, "rgb10": 45}
        additions = {(f"reports-{arch}", f"p20/{key}.csv"): n
                     for arch in ("aarch64", "x86_64") for key, n in extra.items()}
        self.assertEqual(len(reports), 157)
        self.assertEqual({(r["panel"], r["file"]) for r in reports}, previous.keys() | additions.keys())
        for r in reports:
            key = r["panel"], r["file"]
            self.assertRegex(r["sha256"], r"^[0-9a-f]{64}$")
            if key in additions:
                self.assertEqual(r["identical_to_p19"], "")
                self.assertEqual(int(r["rows"]), additions[key])
                # Both hosted architectures produced the same two SharpYUV
                # reports. Their encoders differ from the local toolchain.
                path = ROOT / "docs" / r["file"]
                if r["file"].startswith("p20/c-encode-"):
                    path = folder / "hosted" / path.name
                self.assertEqual(r["sha256"], sha256(path.read_bytes()).hexdigest())
                continue
            self.assertEqual(r["rows"], previous[key]["rows"])
            same = r["sha256"] == previous[key]["sha256"]
            self.assertEqual(r["identical_to_p19"], str(int(same)))
            if r["file"] == "p13-native.csv":
                self.assertEqual(r["sha256"], sha256((folder / "native.csv").read_bytes()).hexdigest())
            elif r["file"] == "p13-rgb8.csv":
                self.assertEqual(r["sha256"], sha256((folder / "c-rgb8.csv").read_bytes()).hexdigest())
            elif r["file"] != "c-rgb8.csv":
                self.assertTrue(same, key)
        with (folder / "native.csv").open() as f:
            panels = list(csv.DictReader(f))
        self.assertEqual(sorted(r["arch"] for r in panels), ["aarch64", "x86_64"])
        for r in panels:
            self.assertEqual([int(r[k]) for k in ("exports", "rust_tests", "layouts", "heic", "avif",
                                                   "exact", "both_rejected", "only_rust", "frames")],
                             [466, 128, 12, 106, 251, 350, 6, 1, 119])

    def test_p20_relocated_static_and_shared_clients(self):
        docs = ROOT / "docs"
        out = docs / "p20/distribution"

        def table(path):
            with path.open() as f:
                return list(csv.DictReader(f))

        # Reconstruct exactly what the static SDK client must emit, including
        # errors, properties, ownership controls and all 351 pixel hashes.
        source = table(docs / "c-read.csv")
        fields = [k for k in source[0] if k.startswith("rust_")]
        keys = ["set", "source", "path", "input"]
        buf = StringIO()
        csv_out = csv.writer(buf, lineterminator="\n")
        csv_out.writerow(keys + [k.removeprefix("rust_") for k in fields])
        csv_out.writerows([r[k] for k in keys + fields] for r in source)
        self.assertEqual(len(source), 357)
        self.assertEqual(sum(r["rust_stage"] == "ok" for r in source), 351)
        records = table(out / "linkage.csv")
        self.assertEqual([r["arch"] for r in records], ["aarch64", "x86_64"])
        for r in records:
            self.assertRegex(r["commit"], r"^[a-f0-9]{40}$")
            self.assertRegex(r["run"], r"^[0-9]+$")
            self.assertEqual(r["public_sha256"], sha256(buf.getvalue().encode()).hexdigest())
            for field, file in (("wide", out / "c-heic-wide.csv"),
                                ("frames", docs / "c-sequences-public.csv"),
                                ("static_sequences", out / "c-static-sequences.csv")):
                self.assertEqual(r[field + "_sha256"], sha256(file.read_bytes()).hexdigest())
            for panel in ("sdk", "sdk-images", "sdk-c11", "sdk-c11-images"):
                build, = [x for x in table(docs / f"p20/perf/{panel}-builds.csv") if x["arch"] == r["arch"]]
                for key, field in (("shared", "rust"), ("static", "archive"), ("decoder", "libde265_rs")):
                    self.assertEqual(r[key + "_sha256"], build[field])
            for file in table(out / "abi.csv"):
                if f"linux-{r['arch']}-gnu" in file["package"]:
                    self.assertEqual(file["sha256"], r[file["linkage"] + "_sha256"])
        wide = table(out / "c-heic-wide.csv")
        self.assertEqual(Counter((r["source"], r["path"], r["bits"], r["format"]) for r in wide),
                         Counter((r["source"], r["path"], r["original_luma"], fmt)
                                 for r in source if r["set"] == "HEIC" and r["original_luma"] in ("10", "12")
                                 for fmt in ("native", "rgba-le", "rgba-be")))
        self.assertEqual(len(wide), 87)
        self.assertTrue(all(",ok," in r["matched_record"] for r in wide))
        animated = table(out / "c-static-sequences.csv")
        self.assertEqual(len(animated), 8)
        self.assertEqual(animated, [dict(r, writer="static") for r in table(docs / "c-sequences.csv")
                                    if r["writer"] == "rust"])

    def test_p20_additional_decode_panels(self):
        folder = ROOT / "docs/p20"
        def table(name):
            with (folder / name).open() as f:
                return list(csv.DictReader(f))

        photos = table("perf/apple-hdr.csv")
        self.assertEqual([r["cpus"] for r in photos], ["1", "4"])
        for r in photos:
            self.assertEqual((int(r["samples"]), int(r["memory_ok"])), (15, 15))
            self.assertGreaterEqual(float(r["saved_percent_min"]), 30)
            self.assertEqual(r["self_ok"], r["both_ok"])
            self.assertEqual(float(r["self_speedup_min"]) >= 2, r["both_ok"] == "15")
        records = table("perf/c-decode.csv")
        scores = table("c-rgb8.csv")
        stages = table("perf/c-stages.csv")
        raw = table("perf/c-trials.csv")
        self.assertEqual((len(records), len(scores), len(stages), len(raw)), (32, 32, 384, 768))
        counts = Counter()
        for r, score in zip(records, scores, strict=True):
            self.assertLessEqual(score.items(), r.items())
            time = float(r["original_self_ns"]) >= 2 * float(r["rust_self_ns"])
            memory = 7 * int(r["original_peak_kib"]) >= 10 * int(r["rust_peak_kib"])
            self.assertEqual([int(r[k]) for k in ("self_ok", "memory_ok", "both_ok")],
                             [int(time), int(memory), int(time and memory)])
            counts[(r["codec"], r["arch"], r["cpus"])] += 1
        self.assertEqual(counts, Counter({key: 4 for key in product(
            ("HEIC", "AVIF"), ("aarch64", "x86_64"), ("1", "2"))}))
        report = {(r["panel"], r["file"]): r["sha256"] for r in table("regression.csv")}
        for build in table("perf/c-builds.csv"):
            self.assertEqual(build["full"], report[("reports-" + build["arch"], "c-rgb8.csv")])
        for r in stages:
            self.assertEqual(int(r["total_kib"]), sum(int(r[k+"_kib"]) for k in
                             ("anonymous", "heif", "decoders", "encoders", "other")))

        def pixels(rows):
            return Counter((r["arch"], r["codec"], r["cpus"], r["source"], r["path"],
                            r["width"], r["height"], r["rgb_sha256"]) for r in rows)

        self.assertEqual(pixels(scores), pixels(table("perf/sdk-decode.csv")))
        primary = [dict(r, codec=codec, source="P20", path=r["sample"])
                   for name, codec in (("heic-decode", "HEIC"), ("decode", "AVIF"))
                   for r in table(f"perf/{name}.csv")
                   if r["runner"] == "hosted" and r.get("worker", "rust") == "rust"]
        self.assertEqual(len(primary), 52)
        self.assertEqual(pixels(primary), pixels(table("perf/sdk-images-decode.csv")))
        self.assertEqual(pixels(primary), pixels(table("perf/sdk-c11-images-decode.csv")))
        self.assertEqual(pixels(scores), pixels(table("perf/sdk-c11-decode.csv")))
        packages = {r["arch"]: r["commit"] for r in table("distribution/linux.csv")}
        for prefix in ("sdk", "sdk-images", "sdk-c11", "sdk-c11-images"):
            builds = table(f"perf/{prefix}-builds.csv")
            if "c11" in prefix:
                self.assertEqual({r["arch"] for r in builds}, set(packages))
                for r in builds:
                    self.assertEqual(r["sdk_revision"], r["revision"])
                    self.assertRegex(r["c11_client"], r"^[0-9a-f]{64}$")
            else:
                self.assertEqual({r["arch"]: r["revision"] for r in builds}, packages)
                self.assertEqual({r["arch"]: r["sdk_revision"] for r in builds}, packages)
            # The clients only request decoders. Neither optional
            # encoder should have resident pages in the installed SDK.
            cold = [r for r in table(f"perf/{prefix}-stages.csv") if r["engine"] == "rust"]
            n = len(table(f"perf/{prefix}-decode.csv"))
            self.assertEqual(Counter(r["stage"] for r in cold), {
                stage: n for stage in ("entry", "init", "input", "read", "handle", "pixels")})
            self.assertEqual({int(r["encoders_kib"]) for r in cold}, {0})

    def test_p19_public_panels(self):
        folder = ROOT / "docs/p19"
        with (folder / "regression.csv").open() as f:
            reports = list(csv.DictReader(f))
        with (ROOT / "docs/p18/regression.csv").open() as f:
            previous = {(r["panel"], r["file"]): r for r in csv.DictReader(f)}
        self.assertEqual(len(reports), len(previous))
        self.assertEqual({(r["panel"], r["file"]) for r in reports}, set(previous))
        for r in reports:
            key = r["panel"], r["file"]
            old = previous[key]
            self.assertEqual(r["rows"], old["rows"])
            self.assertEqual(r["identical_to_p18"], str(int(r["sha256"] == old["sha256"])))
            if r["file"] not in ("c-rgb8.csv", "p13-rgb8.csv"):
                self.assertEqual(r["sha256"], old["sha256"])
            for name in ("native", "quality"):
                if key == ("linux-summary", f"p13-{name}.csv"):
                    self.assertEqual(sha256((folder / f"{name}.csv").read_bytes()).hexdigest(), r["sha256"])

    def test_p19_performance_panels(self):
        def read(name):
            with (ROOT / "docs/p19" / name).open() as f:
                return list(csv.DictReader(f))

        sdk = {v["arch"]: v["libde265_rs_sha256"] for v in read("sdk.csv")}
        self.assertEqual(set(sdk), {"aarch64", "x86_64"})
        for v in read("perf/builds.csv"):
            self.assertEqual(v["rust_de265"], sdk[v["arch"]])
        scores = read("perf/decode.csv")
        self.assertEqual(len(scores), 88)
        self.assertEqual(len({(v["arch"], v["codec"], v["cpus"], v["sample"]) for v in scores}), 88)
        for row in scores:
            speed = float(row["rust_ns"]) * 2 <= float(row["upstream_ns"])
            rss = int(row["rust_kib"]) * 10 <= int(row["upstream_kib"]) * 7
            self.assertEqual([int(row[k]) for k in ("time_ok", "memory_ok", "both_ok")],
                             [speed, rss, speed and rss])
        for codec, expected in (("HEIC", (36, 36, 36, 36)), ("HEIC-control", (36, 4, 23, 0)),
                                ("AVIF", (16, 1, 16, 1))):
            panel = [v for v in scores if v["codec"] == codec]
            self.assertEqual([len(panel)] + [sum(int(v[k]) for v in panel)
                                             for k in ("time_ok", "memory_ok", "both_ok")], list(expected))
        self.assertEqual(len(read("perf/split-trials.csv")), 800)
        self.assertEqual(len(read("perf/latency-trials.csv")), 1296)
        for arch in sdk:
            rows = read(f"conditional-{arch}.csv")
            self.assertEqual(len(rows), 75)
            self.assertTrue(all(v["result"] == "ok" for v in rows))

    def test_p183_snapshot_and_remaining_scope(self):
        folder = ROOT / "docs/p18"
        with (folder / "gaps.csv").open() as f:
            gaps = list(csv.DictReader(f))
        self.assertEqual([(r["模块"], r["条目"]) for r in gaps],
                         historical_features())
        self.assertTrue(all((ROOT / r["证据路径"]).is_file() and r["下一项测试"] for r in gaps))
        with (folder / "offline.csv").open() as f:
            runs = list(csv.DictReader(f))
        with (folder / "candidates.csv").open() as f:
            sdks = {row["arch"]: row for row in csv.DictReader(f)}
        self.assertEqual(sorted(r["arch"] for r in runs), ["aarch64", "x86_64"])
        for row in runs:
            arch = row["arch"]
            self.assertEqual(row["commit"], sdks[arch]["commit"])
            self.assertEqual(row["stable_exports"], "466")
            for name, field in (("packages.lock", "lock"), ("inputs.sha256", "inputs"), ("installed.txt", "installed")):
                data = (folder / (arch + "-" + name)).read_bytes()
                self.assertEqual(sha256(data).hexdigest(), row[field + "_sha256"])
            lock = json.loads((folder / (arch + "-packages.lock")).read_text())
            lines = (folder / (arch + "-installed.txt")).read_text().splitlines()
            pins = {"=".join(line.split()[:2]) for line in lines}
            self.assertEqual(len(pins), int(row["installed"]))
            self.assertEqual(len(lock["apt"]), int(row["pins"]))
            self.assertTrue(set(lock["apt"]) <= pins)
            files = (folder / (arch + "-inputs.sha256")).read_text().splitlines()
            self.assertEqual(sum(line.endswith(".deb") for line in files), int(row["debs"]))
            self.assertTrue(all(f"{h}  {n}" in files for n, h in lock["archives"].items()))

    def test_p182_native_and_tiled_alpha(self):
        with (ROOT / "docs/p18/grid.csv").open() as f:
            grids = list(csv.DictReader(f))
        self.assertEqual(len(grids), 46)
        self.assertEqual(Counter(r["format"] for r in grids), {"heic": 23, "avif": 23})
        for r in grids:
            self.assertEqual((r["threads_1"], r["threads_4"]), ("same", "same"))
            self.assertEqual(r["stored_alpha"], "0" if r["writer"].startswith("libheif_tili") else r["input_alpha"])
        def keys(writer):
            return Counter((r["format"], r["depth"], r["input_alpha"], r["planes_sha256"])
                           for r in grids if r["writer"] == writer)
        self.assertEqual(sum(keys("rust_batch").values()), 10)
        for writer in ("rust_incremental", "libheif_incremental"):
            self.assertEqual(keys(writer), keys("rust_batch"))
        with (ROOT / "docs/p18/grid-gain.csv").open() as f:
            self.assertEqual(len({r["file"] for r in csv.DictReader(f)}), 8)
        with (ROOT / "docs/p18/grid-reference.csv").open() as f:
            self.assertEqual(Counter((r["libheif_write"], r["libheif_decode"], r["rust_open"])
                                     for r in csv.DictReader(f)), {("ok", "2/118", "2/0"): 10})

    def test_p184_browser_output_and_measurement_scope(self):
        def rows(name):
            with (ROOT / f"docs/p18/web-{name}.csv").open() as f:
                return list(csv.DictReader(f))
        cases, frames, memory = rows("cases"), rows("intervals"), rows("memory")
        for runtime in ("chromium", "firefox", "node"):
            data = [r for r in cases if r["runtime"] == runtime]
            self.assertEqual(Counter(r["status"] for r in data), {"decoded": 22, "limit": 4, "invalid": 2})
            detail = [r for r in frames if r["runtime"] == runtime]
            self.assertEqual(len(detail), 193)
            self.assertEqual(Counter(r["case"] for r in detail),
                             {r["case"]: int(r["frames"]) for r in data if r["status"] == "decoded"})
            for row in detail:
                if row["case"].startswith("mab"):
                    self.assertLessEqual(int(row["max_error"]), 1)
                else:
                    self.assertEqual(row["sha256"], row["reference_sha256"])
            if runtime != "node":
                grid = [r for r in memory if r["runtime"] == runtime and r["case"] == "grid48"]
                self.assertEqual(len(grid), 1)
                for metric in ("linear_bytes", "largest_process_hwm_bytes", "sampled_tree_peak_bytes"):
                    self.assertGreater(int(grid[0][metric]), 0)

    def test_p17_partial_feature_boundaries_and_image_results(self):
        with (ROOT / "docs/p17/gaps.csv").open() as stream:
            gaps = list(csv.DictReader(stream))
        partial = historical_features()
        self.assertEqual([(r["模块"], r["条目"]) for r in gaps], partial)
        self.assertLessEqual(set(partial), {(r.group, r.name) for r in self.latest["features"]})
        for r in gaps:
            self.assertTrue(r["验收缺口"] and r["下一项测试"] and (ROOT / r["证据路径"]).is_file())
        with (ROOT / "docs/p17/images.csv").open() as stream:
            images = list(csv.DictReader(stream))
        self.assertEqual(len(images), 44)
        self.assertTrue(all(r["experimental_read"] == "same" for r in images))
        self.assertEqual(sum(r["stable_read"] == "same" for r in images), 40)
        self.assertEqual(sum(r["control"] == "padded_bytes_same" for r in images), 24)

    def test_p15_distinguishes_public_programs_from_private_ports(self):
        rows = self.latest["test-cases"]
        direct = [r for r in rows if "docs/p15/cases.csv" in r.evidence]
        internal = [r for r in rows if "docs/p142-scope.csv" in r.evidence]
        self.assertEqual((len(direct), len(internal)), (303, 243))
        self.assertTrue(all(r.verification in {"已验证", "原版用例通过"} for r in direct))
        self.assertEqual(sum(r.implementation == "已移植" for r in internal), 243)
        self.assertEqual(sum("docs/p15/ports.csv" in r.evidence for r in internal), 144)
        self.assertEqual(sum("docs/p15/sections.csv" in r.evidence for r in self.latest["test-details"]), 60)
        self.assertEqual(sum("docs/p15/options.csv" in r.evidence for r in self.latest["config"]), 19)
        self.assertEqual(sum(r.verification == "上游停用" for r in rows), 2)

    def test_p162_public_rust_ports_keep_branch_and_disabled_status_independent(self):
        with (ROOT / "docs/p16/ports.csv").open() as f:
            cases = list(csv.DictReader(f))
        self.assertEqual(Counter(r["api"] for r in cases), {"C": 122, "C++": 1, "heifio": 19})
        self.assertEqual(Counter(r["mode"] for r in cases), {"default": 141, "modules": 1})
        self.assertEqual(len({r["test"] for r in cases}), 142)
        lifted = [r for r in self.latest["test-cases"] if "docs/p16/ports.csv" in r.evidence]
        self.assertEqual({r.origin for r in lifted}, {r["source"] for r in cases})
        self.assertEqual(len({r.group for r in lifted}), 40)
        old = {r.origin: r.implementation for r in self.tables["test-cases"]}
        self.assertEqual(Counter(old[r.origin] for r in lifted), {"未移植": 96, "部分移植": 46})
        self.assertEqual(sum("docs/p16/mixed-encoders.csv" in r.evidence for r in lifted), 1)
        for table, active in (("test-cases", 546), ("test-targets", 126)):
            rows = [r for r in self.latest[table] if r.verification != "上游停用"]
            self.assertEqual(len(rows), active)
            self.assertTrue(all((r.implementation, r.verification) == ("已移植", "已验证") for r in rows))
        self.assertFalse(any("docs/p16/ports.csv" in r.evidence for r in self.latest["test-details"]))

    def test_p162_branches_have_distinct_post_assertion_records(self):
        with (ROOT / "docs/p16/port-details.csv").open() as f:
            details = list(csv.DictReader(f))
        rows = [r for r in self.latest["test-details"] if "docs/p16/port-details.csv" in r.evidence]
        self.assertEqual(Counter(r.kind for r in rows), {"SECTION": 22, "GENERATE": 6})
        self.assertEqual({r.origin for r in rows}, {r["source"] for r in details})
        self.assertTrue(all((r.implementation, r.verification) == ("已移植", "已验证") for r in rows))
        self.assertEqual(sum("docs/p15/sections.csv" in r.evidence for r in rows), 22)
        self.assertEqual(len({r["test"] for r in details}), 11)
        self.assertEqual(sum(len(r["values"].split("|")) for r in details), 43)
        for r in details:
            source, line = r["source"].split("#L")
            self.assertIn(r["kind"] + "(", self.data[source].splitlines()[int(line) - 1])
            if r["suite"] == "sequence_mixed_bit_depth":
                self.assertEqual(r["values"], "8-to-10|10-to-8")
            if r["suite"] == "derived_images_shared_input_threads":
                self.assertEqual(r["values"], "iovl|iden|grid")
            if r["suite"] == "overlay_amplification":
                self.assertEqual(r["values"], "false|true")

    def test_p173_imports_have_actual_pixel_and_exif_results(self):
        with (ROOT / "docs/p17/ports-io.csv").open() as stream:
            io = list(csv.DictReader(stream))
        with (ROOT / "docs/p17/ports.csv").open() as stream:
            cases = list(csv.DictReader(stream))
        self.assertEqual(Counter(r["api"] for r in cases), {"C": 122, "C++": 1, "Rust": 7, "Rust+C": 12})
        self.assertEqual(Counter(r["suite"] for r in io), {"exif_ifd_loop": 7, "pngdecode": 6, "tiffdecode": 6})
        rows = [r for r in self.latest["test-cases"] if "docs/p17/ports-io.csv" in r.evidence]
        self.assertEqual({r.origin for r in rows}, {item["source"] for item in io})
        self.assertEqual(sum("docs/p17/ports.csv" in r.evidence for r in self.latest["test-cases"]), 142)
        self.assertEqual(sum("docs/p17/ports-io.csv" in r.evidence for r in self.latest["test-targets"]), 3)
        for r in rows:
            self.assertIn("benchmarks/c-api/p162/import.rs", r.evidence)

    def test_p181_completes_both_p173_partial_generators(self):
        with (ROOT / "docs/p17/ports-details.csv").open() as stream:
            data = {item["source"]: item for item in csv.DictReader(stream)}
        rows = self.latest["test-details"]
        self.assertEqual(set(data), {r.origin for r in rows})
        self.assertEqual(Counter(r.verification for r in rows), {"已验证": 210})
        self.assertEqual(Counter(r["scope"] for r in data.values()),
                         {"prior": 93, "dual-port": 28, "rust": 87, "matrix-subset": 2})
        full = [r for r in rows if r.phase == "P19"]
        self.assertEqual({r.origin for r in full}, {f"tests/conversion.cc#L{i}" for i in (526, 528)})
        for r in full:
            self.assertEqual(data[r.origin]["scope"], "matrix-subset")
            self.assertIn("docs/p18/color.csv", r.evidence)
            self.assertIn("crates/heif-pixels/tests/color_state.rs", r.evidence)
        with (ROOT / "docs/p18/color.csv").open() as stream:
            results = list(csv.DictReader(stream))
        self.assertEqual([int(r["pairs"]) for r in results], [74 * 74] * 7)
        self.assertEqual([int(r["original"]) for r in results], [5192, 5192, 4120, 4056, 3192, 2352, 1872])
        self.assertEqual([int(r["rust"]) for r in results], [5196, 5196, 4140, 4076, 3212, 2396, 1916])
        self.assertEqual(sum(int(r["mono_alpha"]) for r in results), 28)
        self.assertEqual(sum(int(r["sampled_alpha"]) for r in results), 128)
        self.assertEqual(len({r["sha256"] for r in results}), 7)
        rerun = [data[r.origin] for r in rows if r.phase in ("P17", "P18", "P19")]
        self.assertEqual((len(rerun), len({test for r in rerun for test in r["test"].split("|")})), (89, 22))
        self.assertTrue(all("docs/p17/ports-details.csv" in r.evidence for r in rows))
        self.assertEqual(data["tests/conversion.cc#L1186"]["values"], "sharp-64x64")
        self.assertEqual(data["tests/conversion.cc#L1682"]["values"], "BT601-red")
        self.assertEqual(len(data["tests/conversion.cc#L1838"]["test"].split("|")), 2)
        self.assertEqual(data["tests/av1_coded_size.cc#L118"]["values"], "21|31")

        def values(suite, *lines):
            return list(zip(*(data[f"tests/{suite}.cc#L{n}"]["values"].split("|") for n in lines), strict=True))
        self.assertEqual(values("image_description_metadata", 417, 422, 423),
                         list(product("012", ("false", "true"), ("false", "true"))))
        for base in (504, 554):
            self.assertEqual(values("conversion", base), [("false",)] + [("true",)] * 6)
            self.assertEqual(values("conversion", base + 6, base + 9), list(product("123", "12")))
        self.assertEqual(values("conversion", 526, 528), [("182", "182")] * 5 + [("38", "38")] * 2)
        self.assertEqual(values("conversion", 576, 578), [("1728", "1728")] * 7)

    def test_p14_execution_overrides_do_not_change_rust_port_counts(self):
        def panel(name):
            with (ROOT / "docs" / f"p142-{name}.csv").open() as f:
                return {(r["suite"], r["source"]): r for r in csv.DictReader(f)}
        cases = panel("cases")
        supplemented = panel("conditional")
        self.assertEqual((len(cases), len(supplemented)), (303, 25))
        self.assertLessEqual(supplemented.keys(), cases.keys())
        cases.update(supplemented)
        failed = panel("gaps")
        self.assertEqual(failed.keys(), {k for k, v in cases.items() if v["rust"] == "fail"})
        targets = {r.name: r for r in self.tables["test-targets"]}
        self.assertEqual(len({k[0] for k in cases}), 85)
        for name in {k[0] for k in cases}:
            self.assertEqual(targets[name].verification == "差异复现", any(k[0] == name for k in failed))
        for old, new in zip(self.ports["test-cases"], self.tables["test-cases"], strict=True):
            self.assertEqual(old.implementation, new.implementation)
            key = (new.group, new.origin)
            result = cases.pop(key, None)
            if result is None:
                if old.verification == "上游停用":
                    self.assertEqual(old, new)
                else:
                    self.assertEqual(old.verification, new.verification)
                    self.assertIn("docs/p142-scope.csv", new.evidence)
            else:
                self.assertIn("docs/p142-cases.csv", new.evidence)
                if key in failed:
                    self.assertEqual(new.verification, "差异复现")
                    self.assertIn("docs/p142-gaps.csv", new.evidence)
                else:
                    self.assertIn(new.verification, ("已验证", "原版用例通过"))
        self.assertFalse(cases)
        private = panel("scope")
        self.assertEqual(len(private), 243)
        self.assertEqual(len({k[0] for k in private}), 41)
        self.assertTrue(all(r["abi"] == "private-cpp" and r["missing_symbol"] for r in private.values()))
        initial = panel("initial-gaps")
        self.assertEqual((len(initial), len(failed)), (135, 98))
        self.assertTrue(failed.keys() < initial.keys())
        self.assertFalse(any(row["category"] == "accepted" for row in failed.values()))
        sections = panel("sections")
        self.assertEqual(Counter(r["result"] for r in sections.values()), {"pass": 44, "fail": 14, "not-reached": 2})
        for r in self.tables["test-details"]:
            if "docs/p142-sections.csv" in r.evidence:
                result = sections.pop((r.group, r.origin))["result"]
                self.assertEqual(r.verification == "差异复现", result == "fail")
        self.assertFalse(sections)
        self.assertEqual(sum("docs/p142-modules.csv" in r.evidence for r in self.tables["config"]), 14)
        self.assertEqual(sum("docs/p142-modules.csv" in r.evidence for r in self.tables["cli"]), 9)
        self.assertEqual(sum("docs/p142-experimental.csv" in r.evidence for r in self.tables["api"]), 21)

    def test_p14_remaining_configuration_dispositions(self):
        settings = {(r.name, r.origin): r for r in self.tables["config"] if "docs/p142-options.csv" in r.evidence}
        self.assertEqual(len(settings), 34)
        self.assertEqual(Counter(r.verification for r in settings.values()), {
            "未验证": 2, "局部验证": 13, "差异复现": 17, "已验证": 1, "上游停用": 1})
        self.assertEqual({r.name for r in self.tables["config"] if r.verification == "未验证"},
                         {"BUILD_FRAMEWORK", "LIBHEIF_PLUGIN_PATH"})
        self.assertEqual(next(r for r in settings.values() if r.name == "LIBHEIF_SECURITY_LIMITS").verification, "已验证")
        for r in settings.values():
            if r.name in {"WITH_LIBDE265", "WITH_X265", "WITH_DAV1D", "WITH_AOM_ENCODER"}:
                self.assertEqual((r.implementation, r.verification), ("部分实现", "差异复现"))

    def test_untrusted_archive_is_rejected_before_parsing(self):
        with self.assertRaisesRegex(ValueError, "checksum"):
            source_files(HERE / "status.tsv")

    def test_abi_and_adjacent_rust_paths_remain_distinct(self):
        items = {r.name: r for r in self.tables["api"]}
        self.assertEqual(items["heif_error_success"].kind, "C 数据")
        self.assertEqual(items["heif_context_add_tiled_image"].kind, "实验函数")
        self.assertEqual(items["heif_property_camera_intrinsic_matrix_alloc"].kind, "扩展声明")
        self.assertEqual(items["heif_error_ok"].kind, "扩展声明")
        self.assertIn("heif-heic", items["heif_decode_image"].evidence)
        cpp = [r for r in self.tables["cpp"] if r.group == "Image" and r.name.startswith("get_plane(")]
        self.assertEqual(len(cpp), 2)
        self.assertEqual(sum(r.name.endswith(" const") for r in cpp), 1)

    @staticmethod
    def c_results(name):
        with (ROOT / "docs" / ("c-" + name + ".csv")).open() as stream:
            return list(csv.DictReader(stream))

    def test_p12_regions_display_and_brand_queries(self):
        areas = self.c_results("areas")
        self.assertEqual(Counter(r["operation"] for r in areas), {"crop": 112, "extract": 112})
        self.assertEqual(Counter(r["status"] for r in areas),
                         {"0/0": 140, "5/0": 14, "5/2006": 56, "6/1000": 14})
        self.assertEqual(len({(r["input"], r["operation"], r["case"]) for r in areas}), 224)
        self.assertEqual(len(self.c_results("brands")), 76)
        public = self.c_results("brands-public")
        self.assertEqual([(r["format"], r["source"], r["path"]) for r in public],
                         [(r["set"], r["source"], r["path"]) for r in self.c_results("read")])
        regions = self.c_results("areas-public")
        self.assertEqual(Counter(r["result"] for r in regions),
                         {"exact": 350, "both-rejected": 6, "only-rust": 1})
        for r, region in zip(public, regions, strict=True):
            for field in ("format", "source", "path", "sha256"):
                self.assertEqual(r[field], region[field])
            if region["result"] == "exact":
                self.assertEqual((region["original"], region["rust"]), ("0/0", "0/0"))
                for key in ("crop_pixels", "extract_pixels"):
                    self.assertRegex(region[key], r"^[0-9a-f]{16}$")
            self.assertRegex(r["sha256"], r"^[0-9a-f]{64}$")
            if r["list"] == "0/0":
                self.assertEqual(int(r["count"]), len(r["brands"].split()))
        pairs = self.c_results("display")
        scenarios = "plain early brand hdr late same repeat zero multi grid cpp".split()
        self.assertEqual([(r["codec"], r["case"]) for r in pairs],
                         list(product(("heic", "avif"), scenarios)))
        for r in pairs:
            self.assertEqual((r["read"], r["comparison"]), ("same", "identical"))
            for key in ("mdat_sha256", "file_sha256"):
                self.assertRegex(r[key], r"^[0-9a-f]{64}$")
            brands = r["compatible"].split()
            self.assertEqual(len(brands), len(set(brands)))
            self.assertEqual("unif" in brands, r["case"] in ("early", "late", "grid", "cpp"))
            if r["case"] in ("hdr", "late", "same", "repeat", "grid", "cpp"):
                self.assertEqual((r["clli"], r["amve"], r["ndwt"], r["pasp"]),
                                 ("1000/400", "45000/15635/16450", "2030000", "4/3"))

    def test_p12_reference_and_exported_subset(self):
        original = {r["name"]: r for r in self.c_results("abi-symbols")}
        rust = {r["name"]: r for r in self.c_results("abi-rust")}
        api = {r.name: r for r in self.tables["api"]}
        self.assertEqual(Counter(r["elf_type"] for r in original.values()), {"FUNC": 465, "OBJECT": 1})
        self.assertEqual(original["heif_error_success"]["object_bytes"], "16")
        self.assertEqual(set(original), {k for k, r in api.items() if r.kind in ("C 函数", "C 数据")})
        excluded = self.c_results("abi-excluded")
        self.assertEqual(Counter(r["kind"] for r in excluded), {"extension": 17, "experimental": 4})
        self.assertEqual({r["name"] for r in excluded}, api.keys() - original.keys())
        self.assertEqual(set(rust), {k for k, row in api.items() if row.implementation != "未实现"})
        api16 = {r.name: r for r in self.latest["api"]}
        # The gated tili writer has independent evidence. It must never be
        # counted as a stable symbol just because its behavior was verified.
        experimental = {r["name"] for r in excluded if r["kind"] == "experimental"}
        tiled = {"heif_context_add_tiled_image"}
        self.assertEqual(set(rust) | tiled, {k for k, row in api16.items() if row.implementation == "已实现"})
        self.assertEqual({k for k, row in api16.items() if row.implementation == "部分实现"},
                         experimental - tiled)
        self.assertTrue(tiled <= experimental and not tiled & set(rust))
        self.assertEqual(Counter(api[k].implementation for k in rust), {"已实现": 466})
        for k, row in rust.items():
            self.assertEqual(row["reference_signature"], original[k]["signature"])
            for field in ("elf_type", "binding", "visibility", "object_bytes"):
                self.assertEqual(row[field], original[k][field])
            self.assertIn("docs/c-abi-rust.csv", api[k].evidence.split())
        self.assertEqual(api["heif_decode_image"].verification, "已验证")
        self.assertIn("RGB8", api["heif_decode_image"].gap)
        self.assertEqual(len(rust), 466)
        for name in ("heif_context_read_from_reader", "heif_image_get_decoding_warnings",
                     "heif_image_add_decoding_warning"):
            self.assertEqual(api[name].implementation, "已实现")
            self.assertEqual(api[name].verification, "已验证")

    def test_final_contracts(self):
        from review import final_calls

        prior = {r.name: r for r in self.api_at_p135 if r.implementation == "部分实现"}
        current = {r.name: r for r in self.ports["api"]}
        calls = final_calls()
        self.assertEqual(set(calls), set(prior))
        self.assertEqual(Counter(r["phase"] for r in calls.values()), {"p136": 69, "p137": 71, "p138": 69})
        for name, call in calls.items():
            now = current[name]
            self.assertEqual(now.group, call["module"])
            self.assertTrue(now.gap.startswith("P13." + call["phase"][-1] + " "))
            self.assertEqual((now.implementation, now.verification), ("已实现", "已验证"))
            self.assertTrue(set(prior[name].evidence.split()).issubset(now.evidence.split()))
            self.assertIn("docs/p13-final-results.csv", now.evidence.split())
            self.assertTrue(call["c"] and call["cxx"])
        for old in self.api_at_p135:
            if old.name not in calls:
                self.assertEqual(current[old.name], old)

    def test_p134_scope_and_evidence(self):
        rows = self.c_results("review")
        self.assertEqual(len(rows), 369)
        self.assertEqual(len({r["符号"] for r in rows}), 369)
        self.assertEqual(Counter(r["验证状态"] for r in rows), {"已验证": 37, "局部验证": 332})
        api = {r.name: r for r in self.tables["api"]}
        for r in rows:
            entry = api[r["符号"]]
            self.assertTrue(r["原版实现"] and r["Rust实现"] and r["客户端动态引用"])
            if entry.gap.startswith(("P13.5 ", "P13.6 ", "P13.7 ", "P13.8 ")):
                self.assertEqual((r["实现状态"], r["验证状态"]), ("部分实现", "局部验证"))
            else:
                self.assertEqual(entry.verification, r["验证状态"])
                self.assertEqual(entry.implementation, r["实现状态"])
                self.assertIn(r["P13.4复核范围与边界"], entry.gap)
            if r["验证状态"] == "已验证":
                self.assertIn("p134-", r["双侧实际调用客户端"])
            self.assertTrue(r["双侧实际调用客户端"])
        self.assertEqual(api["heif_track_decode_next_image"].verification, "已验证")
        self.assertEqual(api["heif_sequence_encoding_options_copy"].verification, "已验证")

    def test_p135_execution_and_scope(self):
        def records(name):
            with (ROOT / "docs" / (name + ".csv")).open() as f:
                return list(csv.DictReader(f))

        rows = records("p135-review")
        calls = records("p135-calls")
        cohort = {r["符号"] for r in self.c_results("review") if r["验证状态"] == "局部验证"
                  and r["模块"] in {"sequences", "properties", "components"}}
        self.assertEqual(Counter(r["模块"] for r in rows), {"sequences": 49, "components": 39, "properties": 35})
        self.assertEqual(sorted(r["符号"] for r in rows), sorted(cohort))
        self.assertEqual([r["symbol"] for r in calls], sorted(cohort))
        live = {r.name: r for r in self.tables["api"] if r.gap.startswith("P13.5 ")}
        self.assertEqual(set(live), cohort)
        archives = records("p13-interfaces")
        self.assertEqual([row["arch"] for row in archives], ["aarch64", "x86_64"])
        for archive in archives:
            self.assertEqual({k: int(v) for k, v in archive.items() if k != "arch"},
                             dict(symbols=123, cases=115, observations=3181, frames=240, packets=480,
                                  samples=357, equal_headers=356))
        details = records("p135-observations")
        self.assertEqual(len(details), 3181)
        self.assertEqual(sum(r["value"].startswith("frame-") for r in details), 240)
        self.assertEqual(sum(r["value"].startswith("packet-") for r in details), 480)
        cases = Counter()
        for row in details:
            self.assertEqual(int(row["line"]), cases[row["case"]])
            cases[row["case"]] += 1
        self.assertEqual(len(cases), 115)
        for r, trace in zip(sorted(rows, key=lambda r: r["符号"]), calls):
            entry = live[r["符号"]]
            self.assertTrue(r["原版实现"] and r["Rust实现"] and r["原版声明"])
            self.assertEqual(entry.group, trace["module"])
            self.assertEqual((entry.implementation, entry.verification), ("已实现", "已验证"))
            self.assertEqual(entry.gap, "P13.5 " + r["P13.5复核范围与边界"])
            self.assertIn("docs/p135-calls.csv", entry.evidence.split())
            self.assertEqual(trace["c"], trace["cxx"])
            for lang, field in (("c", "C双侧用例数"), ("cxx", "C++双侧用例数")):
                labels = trace[lang].split()
                self.assertEqual(labels, sorted(set(labels)))
                self.assertLessEqual(set(labels), cases.keys())
                self.assertEqual(len(labels), int(r[field]))
                self.assertTrue(labels)
        public = records("p135-public")
        self.assertEqual(Counter(r["set"] for r in public), {"HEIC": 106, "AVIF": 251})
        self.assertEqual([(r["source"], r["path"]) for r in public],
                         [(r["source"], r["path"]) for r in self.c_results("read")])
        self.assertEqual([r["path"] for r in public if r["result"] != "equal"], ["broken-truncated.heic"])
        for r in public:
            self.assertEqual(r["upstream"] == r["rust"], r["result"] == "equal")
            self.assertEqual(r["result"], "earlier-rejection" if r["path"] == "broken-truncated.heic" else "equal")
            self.assertRegex(r["sha256"], "^[0-9a-f]{64}$")

    def test_p134_linux_reports(self):
        def load(name):
            with (ROOT / "docs" / (name + ".csv")).open() as f:
                return list(csv.DictReader(f))

        reports = load("p13-review")
        self.assertEqual([r["arch"] for r in reports], ["aarch64", "x86_64"])
        for r in reports:
            fields = "imports tracks contract limits frames plugins called".split()
            self.assertEqual([int(r[k]) for k in fields], [369, 96, 78, 46, 512, 272, 369])
        tracks = load("p134-tracks")
        cases = {r["case"] for r in tracks}
        self.assertEqual(len(cases), 12)
        self.assertEqual(len(tracks), 96)
        self.assertEqual({(r["codec"], r["alpha"], r["writer"], r["case"]) for r in tracks},
                         set(product(["avif", "heic"], ["0", "1"], ["libheif", "rust"], cases)))
        self.assertEqual(sum(int(r["frames"]) for r in tracks), 512)
        self.assertEqual({r["result"] for r in tracks}, {"equal"})
        self.assertEqual(Counter(r["client"] for r in tracks), {"c": 72, "cxx": 24})

        plugins = load("p134-plugins")
        groups = {}
        for row in plugins:
            group = row["writer"], row["reader"], row["client"]
            key = row["input"], int(row["mode"])
            values = groups.setdefault(group, {})
            self.assertNotIn(key, values)
            self.assertRegex(row["layout_pixels_sha256"], "^[0-9a-f]{64}$")
            values[key] = (row["colorspace"], row["chroma"], row["layout_pixels_sha256"])
        self.assertEqual(set(groups), set(product(["rust", "extra"], ["rust", "extra"], ["c", "cpp"])))
        inputs = {"rgb", "rgb444", "rgba", "discard-alpha", "gray", "yuv422", "rgb10", "yuv10"}
        expected = set(product(inputs, range(4))) | {("rgb10", 4), ("yuv10", 4)}
        for values in groups.values():
            self.assertEqual(set(values), expected)
            self.assertEqual(values, groups["extra", "extra", "c"])

        errors = load("p134-contract")
        self.assertEqual(len(errors), 78)
        self.assertEqual(len({(r["group"], r["case"]) for r in errors}), 78)
        for group, versions in (("sequence-options", 5), ("unci-options", 3)):
            self.assertEqual({r["case"] for r in errors if r["group"] == group},
                             {f"{a}-{b}" for a, b in product(range(versions), repeat=2)})
        limits = load("p134-limits")
        self.assertEqual(len(limits), 46)
        self.assertEqual(len({(r["input"], r["limit"], r["value"]) for r in limits}), 46)
        self.assertEqual({(r["code"], r["subcode"]) for r in limits},
                         {("0", "0"), ("2", "0"), ("2", "1000"), ("6", "1000")})

    def test_p12_catalog_and_cpp_reads(self):
        rows = self.c_results("catalog")
        self.assertEqual(Counter(r["set"] for r in rows), {"HEIC": 106, "AVIF": 251})
        keys = [(r["set"], r["source"], r["path"]) for r in rows]
        self.assertEqual(len(set(keys)), 357)
        self.assertEqual(keys, [(r["set"], r["source"], r["path"]) for r in self.c_results("read")])
        self.assertEqual(Counter(r["result"] for r in rows),
                         {"exact": 350, "same-rejection": 5, "different-rejection": 1, "only-rust": 1})
        self.assertEqual({Path(r["path"]).name for r in rows if r["differences"]},
                         {"broken-truncated.heic", "quebec_3layer_op2.avif"})
        both = [r for r in rows if r["original_read"] == r["rust_read"] == "0/0"]
        self.assertEqual(len(both), 353)
        for r in rows:
            self.assertEqual(r["original_sha256"] == r["rust_sha256"], not r["differences"])
            for side in ("original_", "rust_"):
                self.assertEqual(r[side+"native"] == "ok", r[side+"cpp"] == "ok")
            if r in both:
                self.assertTrue(set(filter(None, r["differences"].split("|"))) <=
                                {"image-profile", "image-hdr", "cpp"})
        for key, count, total in (("items", 353, 1011), ("properties", 353, 3807), ("metadata", 56, 80),
                                  ("thumbnails", 10, 11), ("auxiliary", 52, 52), ("depth", 2, 2), ("iso", 15, 15)):
            values = [int(r["rust_"+key]) for r in both]
            self.assertEqual((sum(v > 0 for v in values), sum(values)), (count, total))
        self.assertEqual(sum(r["rust_tiling"] != "1x1" for r in both), 22)
        self.assertEqual(Counter(r["rust_profile"] for r in both),
                         {"00000000": 62, "6e636c78": 286, "70726f66": 5})
        wrappers = [r for r in self.tables["cpp"] if r.implementation != "未实现"]
        self.assertEqual(sum("benchmarks/c-api/consumer.cc" in r.evidence.split() for r in wrappers), 42)
        self.assertEqual(sum("benchmarks/c-api/author.cc" in r.evidence.split() for r in wrappers), 5)
        self.assertEqual(sum("benchmarks/c-api/encode.cc" in r.evidence.split() for r in wrappers), 27)
        self.assertEqual(sum("benchmarks/c-api/display.cc" in r.evidence.split() for r in wrappers), 9)
        self.assertEqual(len(wrappers), 147)
        self.assertEqual(sum("benchmarks/c-api/wrappers.cc" in r.evidence.split() for r in wrappers), 69)
        for r in wrappers:
            self.assertTrue({"benchmarks/c-api/consumer.cc", "benchmarks/c-api/encode.cc",
                             "benchmarks/c-api/display.cc", "benchmarks/c-api/wrappers.cc"} & set(r.evidence.split()))
            self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))

    def test_p12_extensions(self):
        cases = self.c_results("extensions")
        self.assertEqual(len(cases), 27)
        self.assertEqual({r["comparison"] for r in cases}, {"exact"})
        self.assertEqual({(r["codec"], r["case"], r["writer"]) for r in cases if r["codec"] != "-"},
                         set(product(("HEIC", "AVIF"), ("note", "camera", "ref", "group", "mini", "tag"),
                                     ("original", "rust"))))
        plugins = self.c_results("plugins")
        self.assertEqual(len(plugins), 4)
        self.assertEqual({(r["writer"], r["reader"]) for r in plugins}, set(product(("rust", "extra"), repeat=2)))
        self.assertEqual(len({r["yuv_sha256"] for r in plugins}), 1)
        self.assertRegex(plugins[0]["yuv_sha256"], "^[a-f0-9]{64}$")
        optional = self.c_results("optional")
        self.assertEqual(len(optional), 9)
        self.assertEqual({r["comparison"] for r in optional}, {"exact"})
        self.assertEqual({(r["compression"], r["writer"]) for r in optional if r["case"] == "unci"},
                         set(product(("0", "3", "4", "5"), ("rust", "original-extra"))))
        self.assertEqual(Counter(r.implementation for r in self.tables["bindings"]), {"部分实现": 420})
        self.assertEqual(Counter(r.verification for r in self.tables["test-bindings"]), {"已验证": 9})

    def test_p12_sequences(self):
        rows = self.c_results("sequences")
        self.assertEqual(Counter(r["case"] for r in rows), {"repeat": 8, "once": 4, "cap": 4})
        for r in rows:
            self.assertEqual(r["frames"], r["equal_pixels"])
            self.assertEqual(r["timing_metadata"], "exact")
            self.assertEqual(r["raw"], "4" if r["case"] == "cap" else "6")
            if r["codec"] == "HEIC" and r["case"] == "repeat":
                self.assertEqual(r["ffmpeg"], "3/3")
        old = self.c_results("sequences-1.0.15")
        self.assertEqual(len(old), len(rows))
        self.assertEqual([(a["writer"], a["codec"], a["gop"], b["equal_pixels"])
                          for a, b in zip(rows, old) if a != b], [("rust", "HEIC", "lowdelay", "4")])
        public = self.c_results("sequences-public")
        self.assertEqual(Counter(r["codec"] for r in public), {"AVIF": 95, "HEIC": 24})
        for codec, plays, n in [("AVIF", "1", 95), ("HEIC", "0", 24)]:
            frames = [r for r in public if r["codec"] == codec]
            self.assertEqual([int(r["frame"]) for r in frames], list(range(n)))
            self.assertEqual({r["repetitions"] for r in frames}, {plays})
            for r in frames:
                self.assertEqual(r["comparison"], "exact")
                self.assertGreater(int(r["duration"]), 0)
                self.assertRegex(r["yuv_sha256"], "^[a-f0-9]{64}$")

    def test_p12_still_writers(self):
        synthetic = self.c_results("encode")
        public = self.c_results("encode-public")
        self.assertEqual(Counter(r["codec"] for r in synthetic), {"heic": 21, "avif": 21})
        self.assertEqual(Counter(r["codec"] for r in public), {"heic": 8, "avif": 8})
        sources = {(r["source"], r["path"]): r for r in self.c_results("read")}
        for row in public:
            source = sources[row["source"], row["path"]]
            self.assertEqual(row["input_sha256"], source["original_sha256"])
            self.assertEqual(row["quality"], "75")
        self.assertEqual(len({row["input_sha256"] for row in public}), 8)
        for row in synthetic + public:
            for key in ("c_cross_read", "cpp_cross_read", "callback"):
                self.assertEqual(row[key], "exact")
            a, b = int(row["original_bytes"]), int(row["rust_bytes"])
            self.assertEqual(b - a, int(row["delta_bytes"]))
            self.assertAlmostEqual((b - a) * 100 / a, float(row["delta_pct"]), places=4)
            for field in ("decoded_sha256", "psnr", "alpha_psnr", "max", "alpha_max"):
                self.assertEqual(row["original_" + field], row["rust_" + field])
            self.assertEqual(row["same_pixels"], "1")
            self.assertEqual(row["same_mdat"], "1")
            self.assertEqual(row["same_file"], "1")
            self.assertEqual(row["original_file_sha256"], row["rust_file_sha256"])
            self.assertEqual(a, b)
            if row["quality"] == "lossless":
                self.assertEqual(int(row["rust_max"]), 0)
        for codec in ("heic", "avif"):
            controls = {(row["format"], row["quality"]) for row in synthetic
                        if row["codec"] == codec and row["path"] == "standard"}
            self.assertEqual(controls, {(fmt, q) for fmt in ("rgb", "rgba", "420p8", "420p10")
                                        for q in ("35", "75", "95", "lossless")})
        hdr = self.c_results("write-controls")
        self.assertEqual(Counter(r["codec"] for r in hdr), {"heic": 15, "avif": 15})
        for codec in ("heic", "avif"):
            group = [r for r in hdr if r["codec"] == codec]
            self.assertEqual({int(r["orientation"]) for r in group}, set(range(1, 9)))
            self.assertEqual({r["decoded_nclx"] for r in group}, {"9/16/9/0", "9/18/9/0"})
            self.assertEqual({r["bits"] for r in group}, {"10", "12"})
            self.assertEqual({r["chroma"] for r in group}, {"mono", "422", "444"})
        for row in hdr:
            self.assertEqual(row["properties"], "exact")
            self.assertEqual(row["original_bytes"], row["rust_bytes"])
            self.assertEqual(row["same_file"], "1")
            self.assertEqual(row["original_sha256"], row["rust_sha256"])
        parameters = [r for r in self.tables["config"]
                      if r.kind == "编码器参数" and r.group in ("aom", "x265")]
        self.assertEqual(len(parameters), 22)
        for param in parameters:
            self.assertIn("benchmarks/c-api/encoders.c", param.evidence.split())
            self.assertNotEqual(param.verification, "未验证")

    def test_p12_authoring(self):
        rows = self.c_results("author")
        self.assertEqual(Counter((r["codec"], r["writer"]) for r in rows),
                         {(c, w): n for c in ("heic", "avif") for w, n in (("c", 14), ("cpp", 2))})
        cases = {"auto", "portrait", "alpha", "assigned", "metadata", "uri", "compressed",
                 "items", "properties", "aux", "depth", "group", "mixed", "errors", "cover", "layered"}
        for codec in ("heic", "avif"):
            self.assertEqual({r["case"] for r in rows if r["codec"] == codec}, cases)
        for row in rows:
            case = row["case"]
            self.assertEqual(row["c_read"], "exact")
            self.assertEqual(row["cpp_read"], "4/3005" if case == "compressed" else "exact")
            self.assertEqual(row["difference"], "uri-preserved" if case == "uri" else "none")
            self.assertEqual(int(row["rust_bytes"]) - int(row["original_bytes"]), 27 if case == "uri" else 0)
            self.assertEqual(row["original_sha256"] == row["rust_sha256"], case != "uri")
            self.assertEqual(row["original_view"] == row["rust_view"], case != "uri")
            self.assertRegex(row["mdat_sha256"], "^[a-f0-9]{64}$")
            if case == "mixed":
                self.assertEqual([int(row[k]) for k in ("items", "metadata", "thumbnails",
                                                       "auxiliary", "depth", "refs")], [16, 9, 1, 2, 1, 13])

    def test_p127_derived_writes(self):
        rows = self.c_results("derived")
        self.assertEqual(Counter((r["codec"], r["writer"]) for r in rows),
                         {(c, w): n for c in ("heic", "avif") for w, n in (("c", 24), ("cpp", 4))})
        iso = {"gain", "gain3", "gain-grid", "grid-gain", "cpp-gain"}
        for codec in ("heic", "avif"):
            cases = {r["case"]: r for r in rows if r["codec"] == codec}
            self.assertEqual(len(cases), 28)
            self.assertEqual({k for k, r in cases.items() if int(r["iso"])}, iso)
            self.assertEqual(cases["gain3"]["iso"], "3")
            self.assertEqual(cases["rotate"]["size"], "98x116")
            self.assertEqual(cases["line"]["size"], "128x64")
            for name in ("steps", "reverse", "rotate", "reuse"):
                self.assertEqual(cases[name]["tiles"], "4")
                self.assertEqual(cases[name]["primary"], "1")
            for key in ("rgb_fnv64", "size"):
                self.assertEqual(cases["steps"][key], cases["reverse"][key])
            for field in ("grids", "overlays", "identities"):
                self.assertEqual(cases["grid-iden"][field], "1")
            for name, row in cases.items():
                self.assertEqual(row["rust_read"], "exact")
                self.assertEqual(row["original_read"], "both-reject-miaf" if name == "nested" else "exact")
                self.assertEqual(row["decoded"], "rust-output" if name == "nested" else "exact")
                layout = {"iden", "grid-iden", "grid-overlay"}
                kind = ("non-miaf" if name == "nested" else "iso-signaling" if name in iso else
                        "layout" if name in layout else "identical")
                self.assertEqual(row["comparison"], kind)
                self.assertEqual(row["original_sha256"] == row["rust_sha256"], kind == "identical")
                for key in ("original_sha256", "rust_sha256", "mdat_sha256"):
                    self.assertRegex(row[key], "^[a-f0-9]{64}$")

    def test_p12_catalog_controls(self):
        gains = self.c_results("gain-cases")
        self.assertEqual(len(gains), 72)
        self.assertEqual(len({tuple(r[k] for k in ("codec", "transfer", "alpha_bits", "mode", "channels"))
                              for r in gains}), 72)
        for r in gains:
            self.assertEqual(r["result"], "exact")
            self.assertEqual(r["decoded"], {"1": "64x32", "3": "54x27"}[r["channels"]])
        profiles = self.c_results("profile-cases")
        self.assertEqual(len(profiles), 94)
        self.assertTrue(all(not r["differences"] and r["original_sha256"] == r["rust_sha256"]
                            for r in profiles))
        blocks = self.c_results("metadata-cases")
        self.assertEqual(len(blocks), 6)
        self.assertEqual(len({(r["source"], r["fixture"]) for r in blocks}), len(blocks))
        links = self.c_results("relation-cases")
        self.assertEqual(len(links), 24)
        self.assertTrue(all(r["result"] == "exact" for r in links))
        self.assertEqual(sum(int(r["depth"]) for r in links), 8)
        self.assertEqual(sum(int(r["tile_decodes"]) for r in links), 148)
        self.assertEqual(sum(int(r["background_decodes"]) for r in links), 64)

    def test_p13_native_coverage(self):
        features = {r.name: r for r in self.tables["features"]}
        self.assertIn("ARM64", features["公开 C ABI"].gap)
        self.assertIn("plugin-discovery", features["动态插件"].gap)
        config = {(r.group, r.name): r for r in self.tables["config"]}
        for source, option in (("CMakeLists.txt", "PLUGIN_DIRECTORY"),
                               ("CMakeLists.txt", "ENABLE_PLUGIN_LOADING"),
                               ("plugins_unix.cc", "LIBHEIF_PLUGIN_PATH")):
            row = config[source, option]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn("docs/c-discovery.csv", row.evidence.split())
        self.assertEqual(config["plugins_windows.cc", "LIBHEIF_PLUGIN_PATH"].implementation, "未实现")
        with (ROOT / "docs/p13-conditional.csv").open() as stream:
            cases = list(csv.DictReader(stream))
        self.assertEqual(len({(r["crate"], r["harness"], r["test"]) for r in cases}), 64)
        self.assertEqual(Counter(r["group"] for r in cases), {
            "pinned": 24, "fixtures": 29, "parameters": 6, "av1": 1,
            "eight-heic": 1, "eight-avif": 1, "avx2": 2})
        self.assertEqual({r["result"] for r in cases}, {"ok"})

    def test_p13_arm_conditional_coverage(self):
        def inventory(name):
            with (ROOT / "docs" / f"p13-{name}.csv").open() as stream:
                return list(csv.DictReader(stream))

        expected = [tuple(v.replace("avx2", "neon") for v in row.values())
                    for row in inventory("conditional")]
        arm = inventory("conditional-arm64")
        self.assertCountEqual(expected, [tuple(row.values()) for row in arm])
        self.assertEqual({row["crate"] for row in arm if row["group"] == "neon"},
                         {"heif_avif", "heif_heic"})
        observations = inventory("vvc-arm64")
        valid = set(product(["vvenc", "uvg266"], ["default", "0", "70", "100", "lossless"]))
        valid.remove(("uvg266", "lossless"))
        self.assertCountEqual(valid, [(r["encoder"], r["quality"]) for r in observations])
        self.assertEqual(sum(int(r["different_from_default"]) > 0 for r in observations), 6)
        self.assertEqual(max(int(r["max_delta"]) for r in observations), 254)
        for row in observations:
            self.assertEqual((row["scalar"], row["ffmpeg"]), ("exact", "exact"))
            self.assertEqual(int(row["bytes"]), 128 * 128 * 3 // 2)
            self.assertLessEqual(int(row["different_from_default"]), int(row["bytes"]))
            self.assertEqual(int(row["different_from_default"]) == 0, int(row["max_delta"]) == 0)

    def test_p13_installed_public_commands(self):
        with (ROOT / "docs/p13-cli-public.csv").open() as stream:
            entries = list(csv.DictReader(stream))
        columns = ("attempted", "exact", "both_rejected", "only_original", "only_rust", "extra_audio")
        expected = {
            ("heif-info", "HEIC"): (106, 103, 2, 1, 0, 0),
            ("heif-info", "AVIF"): (251, 250, 1, 0, 0, 0),
            ("heif-test", "HEIC"): (103, 103, 0, 0, 0, 0),
            ("heif-test", "AVIF"): (248, 247, 0, 0, 1, 0),
        }
        self.assertEqual(len(entries), 8)
        for arch in ("x86_64", "aarch64"):
            result = {(r["tool"], r["set"]): tuple(int(r[k]) for k in columns)
                      for r in entries if r["arch"] == arch}
            self.assertEqual(result, expected)
        files = self.c_results("read")
        for kind in ("HEIC", "AVIF"):
            decoded = expected["heif-test", kind]
            subset = [r for r in files if r["set"] == kind]
            self.assertEqual(sum(bool(r["original_id"] or r["rust_id"]) for r in subset), decoded[0])
            self.assertEqual(sum(r["result"] == "exact" for r in subset), decoded[1])

    def test_p13_package_coverage(self):
        def rows(name):
            with (ROOT / "docs" / f"p13-{name}.csv").open() as stream:
                return list(csv.DictReader(stream))

        archs = {"aarch64", "x86_64"}
        presets = rows("presets")
        names = {r.name for r in self.ports["config"] if r.kind == "构建预设"}
        self.assertEqual(len(names), 5)
        self.assertEqual(Counter((r["arch"], r["preset"]) for r in presets),
                         Counter(product(archs, names)))
        for row in presets:
            self.assertEqual(row["modules"], "5" if row["preset"] == "release" else "0")
            self.assertEqual(row["library"], "static" if row["preset"] == "fuzzing" else "shared")
            self.assertEqual(row["ctest"], "passed" if row["preset"] in {"develop", "testing"} else "off")
        switches = {r.name for r in self.ports["config"] if r.name.endswith("_PLUGIN")
                    and "cmake/Plugins.cmake" in r.evidence.split()}
        self.assertEqual(switches, {f"WITH_{k}_PLUGIN" for k in
                         ("AOM_DECODER", "AOM_ENCODER", "LIBDE265", "DAV1D", "X265")})
        for table, total in (("commands", 25), ("metadata", 5)):
            records = rows(table)
            labels = {r["comparison"] for r in records}
            self.assertEqual(len(labels), total)
            self.assertEqual(Counter((r["arch"], r["comparison"]) for r in records),
                             Counter(product(archs, labels)))
            self.assertTrue(all(r["result"] == "equal" for r in records))
        cli = self.ports["cli"]
        self.assertEqual(len({r.group for r in cli}), 7)
        self.assertEqual(Counter(r.kind for r in cli), {"长选项": 125, "短选项": 43})
        for table, recognized in (("options", 159), ("development", 168)):
            records = rows(table)
            self.assertEqual(sum(r["parser"] == "recognized" for r in records), recognized)
            for row, probe in zip(cli, records, strict=True):
                self.assertEqual((row.group, row.name, row.origin),
                                 (probe["tool"], probe["option"], probe["source"]))
                self.assertEqual(probe["reference_exit"], probe["rust_exit"])
                self.assertEqual(probe["output"], "equal")
                guarded = "HEIF_ENABLE_EXPERIMENTAL_FEATURES" in row.detail
                self.assertEqual(probe["parser"], "unavailable" if guarded and table == "options" else "recognized")
                self.assertEqual(row.verification == "已验证", row.name in {"--help", "-h", "--version", "-v"})
                self.assertIn(f"docs/p13-{table}.csv", row.evidence.split())

    def test_p12_c_layout_inventory(self):
        layout = self.c_results("abi-layout")
        self.assertEqual(Counter(r["kind"] for r in layout), {
            "alias": 5, "callback": 55, "constant": 321, "enum": 38,
            "field": 204, "opaque-pointer": 15, "struct": 35})
        types = {r.name: r for r in self.tables["types"] if r.kind != "C 宏" and r.group != "experimental"}
        fields = {r.group + "." + r.name for r in self.tables["config"]
                  if "libheif/api" in r.origin and "experimental" not in r.origin}
        self.assertEqual({r["name"] for r in layout}, types.keys() | fields)
        self.assertEqual(sum(r.kind == "C 宏" for r in self.tables["types"]), 84)
        for r in self.latest["types"]:
            if r.group == "experimental" and not r.name.startswith("heif_property_camera_"):
                self.assertEqual(r.implementation, "部分实现")
                self.assertIn("docs/p16/layers.csv", r.evidence)
            else:
                self.assertEqual(r.implementation == "未实现", r.group == "experimental")
        for r in layout:
            if r["kind"] == "constant":
                self.assertEqual(r["value"], types[r["name"]].detail.split("= ")[1])
        for name in ("heif_error", "heif_init_params", "heif_decoding_options", "heif_color_conversion_options",
                     "heif_color_conversion_options_ext", "heif_color_profile_nclx", "heif_security_limits",
                     "heif_reader", "heif_reader_range_request_result", "heif_image_tiling",
                     "heif_depth_representation_info", "heif_property_user_description", "heif_tai_clock_info",
                     "heif_tai_timestamp_packet", "heif_ambient_viewing_environment", "heif_content_light_level",
                     "heif_mastering_display_colour_volume", "heif_decoded_mastering_display_colour_volume"):
            self.assertIn("crates/heif-capi/src/layout.rs", types[name].evidence.split())
        results = self.c_results("contract")
        self.assertEqual(Counter(r["category"] for r in results),
                         {"default": 2, "options": 1, "error": 9, "collection": 1, "pixels": 3})
        self.assertEqual(next(r["value"] for r in results if r["case"] == "copy"), "144")

    def test_p123_reader_callbacks(self):
        rows = self.c_results("reader")
        self.assertEqual(Counter(r["version"] for r in rows), {"1": 13, "2": 16})
        for version in ("1", "2"):
            cases = {r["case"]: r for r in rows if r["version"] == version}
            normal = cases["normal"]
            self.assertEqual((normal["stage"], normal["width"], normal["height"]), ("ok", "1280", "854"))
            self.assertEqual(normal["payload_requested"], str(int(version) - 1))
            self.assertNotEqual(cases["second"]["fnv64"], normal["fnv64"])
            for name in ("growing", "header_only", "retry", "repeat", "reopen"):
                self.assertEqual(cases[name]["fnv64"], normal["fnv64"])
            for name in ("timeout", "eof", "short_read", "failed_seek"):
                row = cases[name]
                self.assertEqual((row["stage"], row["code"], row["subcode"]),
                                 ("decode", "2", "100" if name in ("timeout", "eof") else "0"))
            self.assertEqual(cases["too_small"]["stage"], "read")
        self.assertEqual({r["case"] for r in rows if r["released_errors"] == "1"},
                         {"initial_error", "range_error"})

    def test_p123_stream_vs_memory(self):
        rows = self.c_results("stream")
        memory = self.c_results("read")
        self.assertEqual(len(rows), 357)
        for r, m in zip(rows, memory, strict=True):
            for k in ("set", "source", "path", "result", "original_sha256", "rust_sha256"):
                self.assertEqual(r[k], m[k])
            self.assertEqual(r["original_matches_memory"], "1")
            truncated = r["path"] == "broken-truncated.heic"
            self.assertEqual(r["rust_matches_memory"], "0" if truncated else "1")
            if r["result"] == "both-rejected":
                self.assertEqual(r["original"], r["rust"])
            self.assertEqual(r["original_warnings"], r["rust_warnings"])
        self.assertEqual(Counter(r["rust_warnings"] for r in rows), {"": 353, "2/152": 4})

    def test_p123_limits(self):
        rows = self.c_results("limits")
        self.assertEqual(len(rows), 50)
        defaults = {r["case"] for r in rows if r["stage"] == "default"}
        self.assertEqual(len(defaults), 17)
        config = {r.name: r for r in self.tables["config"] if r.group == "heif_security_limits"}
        self.assertEqual(defaults, set(config) - {"version", "parent"})
        for row in config.values():
            self.assertIn("docs/c-limits.csv", row.evidence.split())
        self.assertEqual([r["value"] for r in rows if r["stage"] == "copy"], list("012345"))
        budget = {(r["case"], int(r["value"])): (r["code"], r["subcode"]) for r in rows}
        for name, start in (("items", 4), ("brands", 3), ("children", 5), ("block", 3279375),
                            ("total", 8533489), ("yuv420", 6895119), ("retained", 11812864)):
            self.assertEqual(budget[name, start - 1], ("6", "1000"))
            self.assertEqual(budget[name, start], ("0", "0"))
        self.assertEqual(budget["pixels", 1280 * 854], ("6", "1000"))
        self.assertEqual(budget["pixels", 1280 * 856], ("0", "0"))
        self.assertEqual(budget["retained", 9000000], ("6", "1000"))
        self.assertEqual(budget["released", 9000000], ("0", "0"))

    def test_p123_progress_and_warnings(self):
        rows = self.c_results("progress")
        self.assertEqual(Counter(r["codec"] for r in rows), {"heic": 90, "avif": 90})
        self.assertEqual(Counter((r["code"], r["warning_codes"]) for r in rows),
                         {("0", ""): 54, ("12", ""): 102, ("0", "12/0"): 24})
        self.assertEqual({r["threads"] for r in rows}, {"0", "1", "4"})
        for r in rows:
            self.assertEqual(len(r["warning_codes"].split()), int(r["warnings"]))
            self.assertEqual(r["rgba8_fnv64"] == "0" * 16, r["code"] == "12")
            if r["threads"] == "0":
                self.assertEqual(r["worker_updates"], "0")
            if r["warnings"] == "1":
                self.assertEqual(r["strict"], "0")
        alerts = self.c_results("warnings")
        self.assertEqual(len(alerts), 18)
        for r in alerts:
            self.assertEqual(len(r["codes"].split()), int(r["warnings"]))
            if r["case"] == "plugin":
                self.assertEqual(r["codes"], "2/135 12/0 2/135")
            elif r["case"] == "range_conflict":
                self.assertEqual(r["codes"].split(), ["2/152"] * (1 if r["pass"] == "0" else 3))
            elif r["case"] == "isolated":
                self.assertEqual(r["codes"], "")

    def test_p12_same_c_client(self):
        rows = self.c_results("read")
        expected = set()
        for label, name in [("HEIC", "heic-public"), ("AVIF", "avif-official")]:
            with (ROOT / "docs" / (name + ".csv")).open() as stream:
                expected.update((label, r.get("source") or r["repository"], r["path"])
                                for r in csv.DictReader(stream))
        self.assertEqual(len(rows), 357)
        self.assertEqual({(r["set"], r["source"], r["path"]) for r in rows}, expected)
        self.assertEqual(Counter((r["set"], r["result"]) for r in rows), {
            ("HEIC", "exact"): 103, ("HEIC", "both-rejected"): 3, ("AVIF", "exact"): 247,
            ("AVIF", "both-rejected"): 3, ("AVIF", "only-rust"): 1})
        self.assertEqual([r["path"] for r in rows if r["result"] == "only-rust"],
                         ["testFiles/Xiph/quebec_3layer_op2.avif"])
        self.assertEqual(sum(r["input"] == "borrow+copy" for r in rows), 2)
        for r in rows:
            if r["result"] == "exact":
                self.assertRegex(r["original_sha256"], "^[0-9a-f]{64}$")
                self.assertTrue(all(r["rust_" + k[9:]] == v for k, v in r.items() if k.startswith("original_")))
        alpha = self.c_results("read-alpha")
        self.assertEqual(len(alpha), 36)
        self.assertEqual({(r["codec"], r["transfer"], r["alpha_bits"], r["mode"]) for r in alpha},
                         set(product(["avif", "heic"], ["sdr", "pq", "hlg"], ["8", "10", "12"], ["straight", "prem"])))
        for r in alpha:
            prem = "1" if r["mode"] == "prem" else "0"
            self.assertEqual((r["premultiplied"], r["out_premultiplied"], r["result"]), (prem, prem, "exact"))

    def test_p122_planes_and_wide_words(self):
        from_read = {(r["set"], r["source"], r["path"]): r["result"] for r in self.c_results("read")}
        rows = self.c_results("planes")
        self.assertEqual(len(rows), len(from_read))
        self.assertEqual({(r["set"], r["source"], r["path"]) for r in rows}, from_read.keys())
        modes = "native passthrough explicit native8 raw rgb-be rgb-le rgba-be rgba-le".split()
        ok = [r for r in rows if r["native"] == "exact"]
        self.assertEqual(len(ok), 350)
        self.assertEqual(Counter(r["explicit_request"] for r in ok),
                         {"420": 167, "422": 25, "444": 108, "mono": 47, "rgb-planar": 3})
        self.assertEqual(Counter(r["original_native"].split()[3].split("/")[-1] for r in ok),
                         {"8": 206, "10": 105, "12": 39})
        self.assertEqual(sum("Alpha:" in r["original_native"] for r in ok), 43)
        self.assertEqual(sum(r["original_preferred"] != r["original_native"].split()[0] for r in ok), 19)
        synthetic = self.c_results("planes-alpha")
        self.assertEqual(len(synthetic), 36)
        for r in rows + synthetic:
            expected = "exact" if r["set"] == "synthetic" else from_read[r["set"], r["source"], r["path"]]
            for mode in modes:
                status = "no-source" if mode == "explicit" and expected != "exact" else expected
                self.assertEqual(r[mode], status, (mode, r["path"]))
            if expected == "exact":
                self.assertEqual(r["original_preferred"], r["rust_preferred"])
                self.assertEqual(r["original_native"], r["rust_native"])
                self.assertRegex(r["original_sha256"], "^[0-9a-f]{64}$")
                self.assertEqual(r["original_sha256"], r["rust_sha256"])

    def test_p122_forced_chroma_filters(self):
        rows = self.c_results("filters")
        fixtures = Counter((r["set"], r["source"], r["path"]) for r in rows)
        self.assertEqual(Counter(fixtures.values()), {32: 18})
        self.assertEqual(len({tuple(r[k] for k in
                                   ("set", "source", "path", "format", "upsampling", "downsampling"))
                              for r in rows}), len(rows))
        self.assertEqual(Counter(r["result"] for r in rows), {"exact": 526, "both-rejected": 50})
        self.assertEqual(Counter(r["format"] for r in rows if r["result"] == "both-rejected"),
                         {"420": 18, "422": 32})
        for r in rows:
            self.assertRegex(r["original_sha256"], "^[0-9a-f]{64}$")
            self.assertEqual(r["original_sha256"], r["rust_sha256"])
            self.assertEqual(r["original"], r["rust"])
            if r["result"] == "both-rejected":
                self.assertEqual((r["downsampling"], r["original"]), ("sharp-yuv", "decode/4/3003"))

    def test_p122_packed_backgrounds(self):
        rows = self.c_results("background")
        cases = {}
        for r in rows:
            key = tuple(r[k] for k in ("codec", "transfer", "alpha_bits", "association", "format"))
            self.assertEqual(r["result"], "exact")
            self.assertRegex(r["sha256"], "^[0-9a-f]{64}$")
            cases.setdefault(key, {})[r["background"]] = r["sha256"]
        self.assertEqual(len(rows), 432)
        self.assertEqual(cases.keys(), set(product(
            ["heic", "avif"], ["sdr", "pq", "hlg"], ["8", "10", "12"], ["straight", "prem"],
            ["rgb8", "rgba8", "rgb-be", "rgb-le", "rgba-be", "rgba-le"])))
        for key, digests in cases.items():
            self.assertEqual(set(digests), {"solid", "checkerboard"})
            self.assertEqual(digests["solid"] != digests["checkerboard"], key[-1] in {"rgb-be", "rgb-le"})

    def test_p122_options_and_grid_callbacks(self):
        options = self.c_results("options")
        rows = {(r["fixture"], r["option"]): r for r in options}
        self.assertEqual(len(rows), 104)
        self.assertEqual(len(rows), len(options))
        for codec in ("heic", "avif"):
            def sample(key):
                return rows[codec, key]["fnv64"]
            self.assertEqual(sample("null"), sample("defaults"))
            self.assertNotEqual(sample("null"), sample("ignore_transformations"))
            self.assertEqual(sample("rgb"), sample("nearest"))
            self.assertNotEqual(sample("rgb"), sample("bilinear"))
            self.assertNotEqual(sample("range_rgb"), sample("range_corrected_rgb"))
            self.assertEqual(sample("range_rgb"), sample("range_v8_no_correction"))
            self.assertNotEqual(sample("range_default"), sample("range_passthrough"))
            self.assertEqual(sample("range_default"), sample("range_explicit_override"))
            self.assertEqual([rows[codec, name]["code"] for name in
                              ("unbound_id", "bind_default", "bound_other_handle", "unbound_after_reread")],
                             ["11", "0", "0", "11"])
        self.assertEqual(rows["heic", "vui_strict"]["subcode"], "135")
        for fixture in ("grid", "grid-sofa", "grid-alpha", "grid-gain"):
            progress = rows[fixture, "progress"]
            cancel = rows[fixture, "cancel"]
            self.assertEqual(progress["starts"], progress["ends"])
            self.assertEqual(int(progress["progress"]), int(progress["starts"]) + int(progress["cancels"]))
            self.assertEqual((cancel["code"], cancel["last"], cancel["ends"]), ("12", "1", "1"))
            self.assertEqual(rows[fixture, "v5_no_cancel"]["cancels"], "0")
        fields = [r for r in self.tables["config"] if r.group in
                  ("heif_decoding_options", "heif_color_conversion_options", "heif_color_conversion_options_ext")]
        self.assertEqual(len(fields), 31)
        self.assertTrue(all("docs/c-options.csv" in r.evidence.split() for r in fields))

    def test_configuration_conditions_and_defaults(self):
        entries = {(r.group, r.name): r for r in self.tables["config"]}
        self.assertIn("默认 ON", entries["CMakeLists.txt", "WITH_DAV1D_PLUGIN"].detail)
        self.assertIn("默认 1000", entries["heif_security_limits", "max_number_of_file_brands"].detail)
        self.assertIn("默认 0", entries["heif_decoding_options", "num_codec_threads"].detail)
        self.assertIn("minimum=0", entries["aom", "quality"].detail)
        self.assertIn("maximum=100", entries["aom", "quality"].detail)
        self.assertNotIn(("rav1e", "quality"), entries)  # Registration is commented out.
        self.assertEqual(entries["svt", "chroma"].verification, "上游停用")
        self.assertIn("OPENJPH", entries["openjph", "tilepart_division"].detail)

    def test_conditional_cases_and_parameterized_branches(self):
        cases = self.tables["test-cases"]
        self.assertEqual({r.name for r in cases if r.verification == "上游停用"},
                         {"Create images", "Encode HDR"})
        self.assertTrue(any("Brotli_FOUND" in r.detail and "NOT (WITH_REDUCED_VISIBILITY)" in r.detail
                            for r in cases))
        details = self.tables["test-details"]
        self.assertEqual(sum(r.kind == "GENERATE" for r in details), 63)
        self.assertTrue(any("from_range(GetAllColorStates(GetUnsupportedMatrices()))" in r.name
                            for r in details))

    def test_public_heic_evidence(self):
        entries = {r.name: r for r in self.tables["features"]}
        for name in ("HEIC 解码", "HEVC 配置", "Alpha 通道"):
            for path in ("docs/heic-public.csv", "benchmarks/heic-public/test_replay.py"):
                self.assertIn(path, entries[name].evidence.split())
        self.assertIn("202 项", entries["HEIC 解码"].gap)
        self.assertIn("pixi", entries["HEVC 配置"].gap)
        decoders = {r.name: r for r in self.tables["codecs"] if r.kind == "解码"}
        self.assertIn("docs/heic-public.csv", decoders["libde265"].evidence.split())
        self.assertNotIn("docs/heic-public.csv", decoders["dav1d"].evidence.split())

    def test_heic_scope_is_independent_from_abi_and_full_port(self):
        entries = {r.name: r for r in self.tables["features"]}
        self.assertEqual(entries["HEIC 编码"].verification, "已验证")
        self.assertIn("64", entries["HEIC 编码"].detail)
        for name in ("HEIC 小图编码", "AVIF 10 位解码", "AVIF 4:4:4 解码"):
            self.assertEqual(entries[name].implementation, "已实现")
            self.assertEqual(entries[name].verification, "已验证")
            self.assertIn("docs/p6.zh-CN.md", entries[name].evidence)
        for name in ("HEIC 10 位解码", "AVIF 10 位 4:4:4 解码"):
            self.assertEqual(entries[name].implementation, "已实现")
            self.assertEqual(entries[name].verification, "已验证")
            self.assertIn("docs/p6-depth.zh-CN.md", entries[name].evidence)
        self.assertEqual(entries["HDR 转 SDR"].implementation, "部分实现")
        self.assertEqual(entries["AV1 配置"].verification, "局部验证")
        self.assertIn("4:2:0 仍拒绝 3", entries["AV1 配置"].gap)
        self.assertIn("保留值 3", entries["AV1 配置"].gap)
        self.assertIn("199", entries["HEIC 小图编码"].detail)
        self.assertEqual(entries["平面输出"].implementation, "部分实现")
        backend, = [r for r in self.tables["codecs"] if r.name == "x265"]
        self.assertEqual(backend.implementation, "部分实现")
        options = {r.name: r for r in self.tables["config"] if r.group == "x265"}
        self.assertIn("medium", options["preset"].gap)
        self.assertEqual(entries["无损编码"].implementation, "部分实现")
        for name in ("HEIC 4:4:4 解码", "HEIC 10 位编码", "AVIF 10 位编码",
                     "HEIC RGB8 无损编码", "AVIF RGB8 无损编码",
                     "HEIC 4:2:0 无损编码", "AVIF 4:2:0 无损编码"):
            self.assertEqual(entries[name].implementation, "已实现")
            self.assertEqual(entries[name].verification, "已验证")
            self.assertIn("docs/p6-encode.zh-CN.md", entries[name].evidence)
        params = {(r.group, r.name): r for r in self.tables["config"]}
        for codec in ("aom", "x265"):
            for name in ("chroma", "lossless"):
                self.assertEqual(params[codec, name].implementation, "部分实现")
                self.assertEqual(params[codec, name].verification, "局部验证")
        lossless, = [r for r in self.tables["api"] if r.name == "heif_encoder_set_lossless"]
        self.assertEqual(lossless.implementation, "已实现")
        self.assertIn("encode_lossless", lossless.gap)
        cases = {r.name: r for r in self.tables["test-cases"]}
        self.assertEqual(cases["HEVC ispe odd size"].implementation, "部分移植")
        self.assertEqual(cases["AVIF ispe odd size"].implementation, "部分移植")
        self.assertEqual(cases["x265 rejects oversized images"].verification, "原版用例通过")

    def test_native_rows_do_not_imply_general_conversion_or_c_abi_support(self):
        entries = {r.name: r for r in self.tables["features"]}
        for name in ("单色", "4:2:2 采样", "4:4:4 采样"):
            self.assertEqual(entries[name].implementation, "部分实现")
            self.assertEqual(entries[name].verification, "局部验证")
            self.assertIn("编码", entries[name].gap)
        for name in ("HEIC 单色解码", "AVIF 单色解码", "HEIC 4:2:2 解码",
                     "AVIF 4:2:2 解码", "原生平面只读访问"):
            self.assertEqual(entries[name].implementation, "已实现")
            self.assertEqual(entries[name].verification, "已验证")
            self.assertIn("benchmarks/libheif/test_p6.py", entries[name].evidence)
            self.assertIn("docs/p6-planes.zh-CN.md", entries[name].evidence)
        api = {r.name: r for r in self.api_at_p135}
        self.assertNotEqual(api["heif_image_get_plane_readonly2"].verification, "已验证")

    def test_fifth_batch_native_encoding_and_heic_444_decode(self):
        evidence = "docs/p6-native.zh-CN.md"
        entries = {r.name: r for r in self.tables["features"]}
        for codec in ("HEIC", "AVIF"):
            for feature in ("单色编码", "4:2:2 编码", "4:4:4 编码"):
                row = entries[f"{codec} {feature}"]
                self.assertEqual((row.implementation, row.verification), ("已实现", "已验证"))
                for term in ("8/10 位", "全范围 NCLX 1/13/6", "Q80", "无损"):
                    self.assertIn(term, row.detail)
                self.assertIn(evidence, row.evidence)
                self.assertIn("benchmarks/libheif/test_encode_formats.py", row.evidence)
                self.assertIn(f"crates/heif-{codec.lower()}/tests/encode.rs", row.evidence)
        row = entries["HEIC 4:4:4 解码"]
        for output in ("RGB8", "原生平面", "借用"):
            self.assertIn(output, row.detail)
        self.assertIn("benchmarks/libheif/test_p6.py", row.evidence)
        self.assertIn(evidence, row.evidence)
        self.assertIn("check_heic444.py", entries["编码质量"].evidence)
        for quality in ("Q0", "Q10"):
            self.assertIn(quality, entries["HEIC 4:4:4 编码"].gap)

        params = {(r.group, r.name): r for r in self.tables["config"]}
        backends = {(r.kind, r.name): r for r in self.tables["codecs"]}
        self.assertEqual(backends["解码", "libaom"].implementation, "部分实现")
        self.assertIn(evidence, backends["解码", "libde265"].evidence)
        for backend, plugin in (("libaom", "aom"), ("x265", "x265")):
            for row in (backends["编码", backend], params[plugin, "chroma"], params[plugin, "lossless"]):
                self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
                self.assertIn(evidence, row.evidence)
                for layout in ("单色", "4:2:0", "4:2:2", "4:4:4"):
                    self.assertIn(layout, row.gap)
        api = {r.name: r for r in self.api_at_p135}
        for name in ("heif_context_encode_image", "heif_encoder_set_lossy_quality", "heif_encoder_set_lossless"):
            expected = ("部分实现", "局部验证") if name == "heif_context_encode_image" else ("已实现", "已验证")
            self.assertEqual((api[name].implementation, api[name].verification), expected)
            self.assertIn("4:4:4", api[name].gap)

    def test_sixth_batch_buffers_are_scoped_rust_interfaces(self):
        evidence = "docs/p6-buffers.zh-CN.md"
        entries = {r.name: r for r in self.tables["features"]}
        for name, test, method in (
            ("HEIC 原地平面编码", "heic/tests/encode.rs", "encode_planar_in_place"),
            ("HEIC 解码到复用连续平面", "heic/tests/decode.rs", "decode_planar_into"),
            ("AVIF 解码到复用连续平面", "avif/tests/decode.rs", "decode_planar_into"),
        ):
            row = entries[name]
            self.assertEqual((row.implementation, row.verification), ("已实现", "已验证"))
            depths = "8/10/12 位"
            for term in (depths, "单色", "4:2:0", "4:2:2", "4:4:4"):
                self.assertIn(term, row.detail)
            self.assertIn(method, row.gap)
            for path in (evidence, "benchmarks/libheif/test_buffers.py", "crates/heif-" + test):
                self.assertIn(path, row.evidence.split())
        self.assertNotIn("AVIF 原地平面编码", entries)
        self.assertIn("保留容量", entries["HEIC 原地平面编码"].gap)
        for name in ("图像和平面", "平面输出", "通用上下文", "资源限制"):
            self.assertEqual(entries[name].implementation, "部分实现")
            self.assertIn(evidence, entries[name].evidence)
        api = {r.name: r for r in self.api_at_p135}
        for name in ("heif_image_create", "heif_image_add_plane_safe", "heif_image_get_plane2",
                     "heif_decode_image", "heif_context_encode_image", "heif_image_extend_padding_to_size"):
            expected = ("已实现", "已验证") if name == "heif_image_get_plane2" else ("部分实现", "局部验证")
            self.assertEqual((api[name].implementation, api[name].verification), expected)
            self.assertIn(evidence, api[name].evidence)
        self.assertIn("安全限制", api["heif_image_add_plane_safe"].gap)
        self.assertIn("decode_planar_into", api["heif_decode_image"].gap)
        self.assertIn("encode_planar_in_place", api["heif_context_encode_image"].gap)

    def test_12bit_decode_and_encode_scope(self):
        evidence = "docs/p6-12bit.zh-CN.md"
        entries = {r.name: r for r in self.tables["features"]}
        backends = {(r.kind, r.name): r for r in self.tables["codecs"]}
        for codec, decoder, encoder in (("HEIC", "libde265", "x265"), ("AVIF", "dav1d", "libaom")):
            decoded = entries[f"{codec} 12 位解码"]
            self.assertEqual((decoded.implementation, decoded.verification), ("已实现", "已验证"))
            for term in ("单色", "4:2:0", "4:2:2", "4:4:4", "全范围 1/13/6", "有限范围 1/1/1"):
                self.assertIn(term, decoded.detail)
            for output in ("RGB8", "独立连续平面", "复用输出", "借用行", "全部 12 位"):
                self.assertIn(output, decoded.gap)
            for path in (evidence, "benchmarks/libheif/test_p6.py", f"crates/heif-{codec.lower()}/tests/decode.rs"):
                self.assertIn(path, decoded.evidence.split())
            self.assertIn(evidence, entries[f"{codec} 解码到复用连续平面"].evidence)
            self.assertIn("8/10/12 位", backends["解码", decoder].gap)
            self.assertIn(evidence, backends["解码", decoder].evidence)
            encoded = entries[f"{codec} 12 位编码"]
            self.assertEqual((encoded.implementation, encoded.verification), ("已实现", "已验证"))
            for term in ("单色", "4:2:0", "4:2:2", "4:4:4", "Q80", "无损", "全范围 NCLX 1/13/6"):
                self.assertIn(term, encoded.detail)
            self.assertIn("docs/p6-encode12-wide.zh-CN.md", encoded.evidence)
            self.assertIn("benchmarks/libheif/test_encode_formats.py", encoded.evidence)
            self.assertIn(f"crates/heif-{codec.lower()}/tests/encode.rs", encoded.evidence)
            self.assertIn("8/10/12 位", backends["编码", encoder].gap)
        aggregate = entries["其他高位深路径"]
        self.assertEqual((aggregate.implementation, aggregate.verification), ("已实现", "已验证"))
        self.assertIn("12 位编码", aggregate.gap)
        self.assertIn("本机字节序", entries["原生平面只读访问"].gap)
        self.assertIn("Profile 2", entries["AV1 配置"].gap)
        self.assertIn("tools/compatibility/probe.py", entries["AVIF 12 位解码"].evidence)
        api = {r.name: r for r in self.api_at_p135}
        for name in ("heif_decode_image", "heif_image_get_bits_per_pixel_range", "heif_image_get_plane_readonly2",
                     "heif_image_get_plane2", "heif_context_encode_image"):
            expected = ("已实现", "已验证") if name == "heif_image_get_plane2" else ("部分实现", "局部验证")
            self.assertEqual((api[name].implementation, api[name].verification), expected)
            self.assertIn("12 位", api[name].gap)
            self.assertIn(evidence, api[name].evidence)

    def test_alpha_benchmarks_cover_only_the_measured_rust_paths(self):
        report = "docs/alpha-full.zh-CN.md"
        owned_test = "tools/compatibility/owned_alpha.rs"
        rows = [r for r in self.tables["codecs"] if report in r.evidence.split()]
        self.assertEqual({(r.kind, r.name) for r in rows},
                         {("编码", "x265"), ("编码", "libaom"), ("解码", "libde265"), ("解码", "dav1d")})
        for row in rows:
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertEqual(owned_test in row.evidence.split(), row.kind == "解码")
        features = {r.name: r for r in self.tables["features"]}
        for name in ("编码质量", "无损编码", "图像和平面", "平面输出", "原生平面只读访问", "Alpha 通道"):
            self.assertIn(report, features[name].evidence.split())
        self.assertIn(owned_test, features["平面输出"].evidence.split())
        self.assertNotIn(report, features["预乘 Alpha"].evidence.split())
        self.assertEqual(features["Alpha 通道"].verification, "局部验证")
        api = {r.name: r for r in self.api_at_p135}
        for name in ("heif_decode_image", "heif_context_encode_image"):
            self.assertIn(report, api[name].evidence.split())
            self.assertEqual((api[name].implementation, api[name].verification), ("部分实现", "局部验证"))

    def test_alpha_support_distinguishes_still_and_sequence_options(self):
        entries = {r.name: r for r in self.tables["features"]}
        self.assertEqual(len(self.tables["features"]), 145)
        self.assertIn("不透明主图", entries["宽通道与字节序"].detail)
        self.assertIn("decode_wide_rgba", entries["宽通道与字节序"].gap)
        self.assertIn("with_decoded_alpha_planes", entries["原生平面只读访问"].gap)
        self.assertIn("decode_planar_with_alpha_into", entries["图像和平面"].gap)
        for term in ("同尺寸", "同编码", "同位深", "8/10/12 位", "114 组", "96 组", "18 组", "多辅助图"):
            self.assertIn(term, entries["Alpha 通道"].gap)
        params = {(r.group, r.name): r for r in self.tables["config"]}
        for name in ("alpha-quality", "lossless-alpha"):
            item = params["aom", name]
            self.assertEqual((item.implementation, item.verification, item.phase), ("部分实现", "局部验证", "P7"))
            self.assertIn("AlphaOptions.alpha", item.gap)
            self.assertNotIn(("x265", name), params)
        for key in (("aom", "alpha-min-q"), ("aom", "alpha-max-q")):
            self.assertEqual((params[key].implementation, params[key].verification), ("部分实现", "局部验证"))
        sequence = params["heif_sequence_encoding_options", "save_alpha_channel"]
        self.assertEqual((sequence.implementation, sequence.verification), ("已实现", "已验证"))
        self.assertIn("push_frame", sequence.gap)
        self.assertEqual(params["aom", "aom:*"].phase, "P6")
        self.assertIn("Rust 扩展", params["x265", "quality"].gap)
        save = params["heif_encoding_options", "save_alpha_channel"]
        self.assertEqual((save.implementation, save.verification), ("已实现", "已验证"))
        api = {r.name: r for r in self.api_at_p135}
        for name, term in (("heif_decode_image", "decode_planar_with_alpha_into"),
                           ("heif_context_encode_image", "encode_planar_with_alpha"),
                           ("heif_image_handle_has_alpha_channel", "单色 Alpha")):
            self.assertEqual((api[name].implementation, api[name].verification), ("部分实现", "局部验证"))
            self.assertIn(term, api[name].gap)
        for item in (entries["Alpha 通道"], entries["预乘 Alpha"], params["aom", "alpha-quality"],
                     params["aom", "lossless-alpha"], save, api["heif_decode_image"], api["heif_context_encode_image"]):
            for path in ("tools/compatibility/alpha.rs", "tools/compatibility/alpha.c", "docs/p7-alpha.zh-CN.md"):
                self.assertIn(path, item.evidence.split())

    def test_alpha_depth_evidence_and_grid_association(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("Alpha 通道", "预乘 Alpha", "AVIF ISO HDR 合成", "网格解码"):
            for path in ("docs/alpha-depth.csv", "docs/alpha-hdr.csv", "docs/alpha-depth.zh-CN.md",
                         "benchmarks/alpha/run.py", "benchmarks/avif-gain/alpha-hdr.py"):
                self.assertIn(path, features[name].evidence.split())
        self.assertIn("encode_planar_with_alpha_depth", features["Alpha 通道"].gap)
        self.assertIn("convert_alpha", features["预乘 Alpha"].gap)
        self.assertIn("逐块 prem", features["网格解码"].gap)
        self.assertIn("decode_planar_with_native_alpha_into", features["平面输出"].gap)
        self.assertNotIn("缺预乘 HDR", features["AVIF ISO HDR 合成"].gap)
        bits = (8, 10, 12)
        pending = set(product(("avif", "heic"), ("400", "420", "422", "444"), bits, bits, ("True", "False")))
        with (ROOT/"docs/alpha-depth.csv").open() as source:
            for row in csv.DictReader(source):
                color, alpha = int(row["color_bits"]), int(row["alpha_bits"])
                pending.remove((row["codec"], row["sampling"], color, alpha, row["premultiplied"]))
                self.assertEqual(int(row["alpha_codes"]), 1 << alpha)
                self.assertEqual(int(row["wide_bits"]), max(color, 10))
                self.assertEqual(int(row["preserve_wide_bits"]), max(color, alpha, 10))
                self.assertEqual(int(row["libheif_wide_alpha_codes"]), 1 << min(color, alpha))
                self.assertEqual(int(row["preserve_wide_alpha_codes"]), 1 << alpha)
                self.assertEqual(int(row["conversions_checked"]), 3 if color == 8 else 2)
                self.assertEqual(row["preserve_conversions_checked"], row["conversions_checked"])
                self.assertEqual(row["rgba8_equal"], "True" if color == 8 else "")
                self.assertEqual(row["preserve_rgba8_equal"], row["rgba8_equal"])
                for column in ("native_equal", "normalized_equal", "flag_equal", "setter_flag_only",
                               "rgba_le_equal", "rgba_be_equal", "formula_equal",
                               "preserve_le_equal", "preserve_be_equal", "preserve_formula_equal"):
                    self.assertEqual(row[column], "True")
        self.assertFalse(pending)
        modes = ("straight", "prem")
        pending = set(product(("sdr", "pq", "hlg"), bits, modes, modes, ("1", "4")))
        hashes = {}
        with (ROOT/"docs/alpha-hdr.csv").open() as source:
            for row in csv.DictReader(source):
                key = row["transfer"], int(row["alpha_bits"]), row["input"], row["output"]
                pending.remove((*key, row["threads"]))
                self.assertEqual(int(row["color_bits"]), 8 if key[0] == "sdr" else 10)
                self.assertEqual(row["equal"], "True")
                digest = row["rgba16_sha256"]
                self.assertRegex(digest, r"^[0-9a-f]{64}$")
                self.assertEqual(hashes.setdefault(key, digest), digest)
        self.assertFalse(pending)

    def test_interleaved_precision_policies_are_distinct_from_alpha_composition(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("宽通道与字节序", "Alpha 通道"):
            row = features[name]
            for policy in ("AlphaPrecision::Preserve", "AlphaPrecision::Libheif"):
                self.assertIn(policy, row.gap)
            for file in ("docs/alpha-depth.csv", "docs/avif-alpha-precision.csv",
                         "crates/heif-pixels/src/color/rgba/tests.rs", "benchmarks/avif-gain/official.py"):
                self.assertIn(file, row.evidence.split())
        with (ROOT/"docs/alpha-depth.csv").open() as source:
            cases = list(csv.DictReader(source))
        self.assertEqual(sum(r["wide_bits"] != r["preserve_wide_bits"] for r in cases), 32)
        self.assertEqual(sum(r["libheif_wide_alpha_codes"] != r["preserve_wide_alpha_codes"]
                             for r in cases), 48)
        self.assertEqual(sum(int(r["wide_alpha_max_delta"]) == 1 for r in cases), 64)
        for row in cases:
            if row["color_bits"] == "8":
                self.assertEqual(int(row["rgba8_alpha_max_delta"]), int(row["alpha_bits"] != "8"))
            else:
                self.assertEqual((row["rgba8_alpha_max_delta"], row["rgba8_alpha_diff_pixels"]), ("", ""))

    def test_pixels_and_collections_have_scoped_reference_checks(self):
        entries = {r.name: r for r in self.tables["features"]}
        for name, path in (("宽通道与字节序", "benchmarks/libheif/check_wide.py"),
                           ("像素宽高比", "crates/heif-core/tests/items.rs")):
            self.assertEqual((entries[name].implementation, entries[name].verification),
                             ("已实现", "已验证"))
            self.assertIn(path, entries[name].evidence)
        for name in ("Alpha 通道", "预乘 Alpha", "缩略图", "多图与主图选择", "通用 item"):
            self.assertEqual((entries[name].implementation, entries[name].verification),
                             ("部分实现", "局部验证"))
            self.assertIn("tools/compatibility/multi_image.rs", entries[name].evidence)
        collection = entries["多图与主图选择"]
        for term in ("mux_collection", "mux_images", "1–1000", "100 个去重属性", "256 MiB"):
            self.assertIn(term, collection.gap)
        self.assertIn("docs/p7-collections.zh-CN.md", collection.evidence)
        limits = {r.name: r for r in self.tables["config"] if r.group == "heif_security_limits"}
        for key in ("max_items", "max_children_per_box"):
            self.assertEqual(limits[key].implementation, "部分实现")
            self.assertEqual(limits[key].verification, "局部验证")
            self.assertIn("crates/heif-core/tests/pair/collection.rs", limits[key].evidence)
        self.assertIn("ipco 限 100 个属性", limits["max_children_per_box"].gap)
        self.assertIn("encode_with_thumbnail", entries["缩略图"].gap)
        cases = {r.origin: r for r in self.tables["test-cases"]}
        for module, lines in (("conversion", (777, 827, 874, 942)), ("scale_plane_checks", (97,)),
                              ("extract_area_plane_checks", (62, 92))):
            for line in lines:
                case = cases[f"tests/{module}.cc#L{line}"]
                self.assertEqual((case.implementation, case.verification), ("已移植", "已验证"))
                self.assertIn("crates/heif-pixels/tests/", case.evidence)
        for module, line in (("scale_plane_checks", 82), ("extract_area_plane_checks", 47)):
            case = cases[f"tests/{module}.cc#L{line}"]
            self.assertEqual((case.implementation, case.verification), ("部分移植", "局部验证"))

    def test_relationships_and_mixed_layouts_have_bounded_rust_evidence(self):
        features = {row.name: row for row in self.tables["features"]}
        report = "docs/p7-relationships.zh-CN.md"
        for name, terms in {
            "多图与主图选择": ("同编码", "混排", "72 个文件", "240 个图像项", "pitm", "ftyp"),
            "图像引用": ("from_file", "改绑", "解绑", "thmb", "auxl", "prem", "多目标"),
            "通用 item": ("append", "replace", "保留 ID"),
            "缩略图": ("set_thumbnail", "多张缩略图", "宽高"),
            "任意辅助图": ("auxiliary_type", "alpha_image_id", "depth_image_id", "other_auxiliary_images"),
            "深度图": ("depth_image_id", "decode_depth", "set_depth", "depth_representation", "depth_distance_at"),
            "Alpha 通道": ("decode_item_rgba", "decode_item_planar_with_alpha", "decode_item_wide_rgba"),
            "自定义属性": ("非必要扩展", "UUID", "拒绝未知必要属性", "C 接口关联原始属性"),
        }.items():
            with self.subTest(feature=name):
                row = features[name]
                self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
                self.assertIn(report, row.evidence.split())
                for term in terms:
                    self.assertIn(term, row.gap)
        for name in ("图像引用", "自定义属性"):
            self.assertIn("crates/heif-core/tests/pair/relationships.rs", features[name].evidence.split())
            self.assertIn("crates/heif-core/src/pair/collection/import.rs", features[name].evidence.split())
        for name in ("深度图", "任意辅助图", "缩略图", "Alpha 通道"):
            for ext in ("rs", "c"):
                self.assertIn("tools/compatibility/multi_image." + ext, features[name].evidence.split())
        params = {(r.group, r.name): r for r in self.tables["config"]}
        self.assertIn("1000 条单目标引用", params["heif_security_limits", "max_children_per_box"].gap)
        self.assertIn("固定单线程", params["heif_decoding_options", "num_codec_threads"].gap)
        self.assertIn("混排", params["heif_encoding_options", "output_nclx_profile"].gap)
        for codec in ("libde265", "dav1d"):
            row, = [r for r in self.tables["codecs"] if r.kind == "解码" and r.name == codec]
            self.assertIn("decode_depth", row.gap)
            self.assertIn(report, row.evidence.split())

    def test_relationship_abi_reads_and_collection_writes(self):
        api = {r.name: r for r in self.api_at_p135}
        for name, term in {
            "context_add_item": "隐藏项",
            "context_add_item_reference": "auxl",
            "context_add_item_references": "多目标",
            "context_assign_thumbnail": "先传缩略图再传主图",
            "context_set_primary_image": "ftyp",
            "context_get_image_handle": "decode_item_wide_rgba",
            "context_write": "ImageCollection::write",
            "image_handle_has_depth_image": "depth_image_id",
            "image_handle_get_number_of_depth_images": "至多一张",
            "image_handle_get_list_of_depth_image_IDs": "depth_image_id",
            "image_handle_get_depth_image_handle": "decode_depth",
            "image_handle_get_list_of_auxiliary_image_IDs": "other_auxiliary_images",
            "image_handle_get_auxiliary_type": "auxiliary_type",
            "item_add_raw_property": "必需位",
        }.items():
            with self.subTest(symbol=name):
                row = api["heif_" + name]
                expected = ("已实现", "已验证") if name == "item_add_raw_property" else ("部分实现", "局部验证")
                self.assertEqual((row.implementation, row.verification), expected)
                self.assertIn(term, row.gap)
                new_writer = name.startswith("context_add_item") or name in ("context_assign_thumbnail", "item_add_raw_property")
                evidence = "docs/c-author.csv" if new_writer else "docs/p7-relationships.zh-CN.md"
                self.assertIn(evidence, row.evidence.split())
        for name in ("heif_image_handle_get_depth_image_representation_info", "heif_depth_representation_info_free"):
            row = api[name]
            expected = ("已实现", "已验证") if name.endswith("_free") else ("部分实现", "局部验证")
            self.assertEqual((row.implementation, row.verification), expected)
            self.assertIn("ImageIndex::depth_representation", row.gap)
            self.assertIn("docs/sequence-depth.csv", row.evidence.split())

    def test_annotation_properties_and_sample_auxiliary_data(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("GIMI", "TAI", "OMAF", "文本", "元数据轨道", "原始样本"):
            self.assertIn("docs/annotations.csv", features[name].evidence.split())
        related = [r for r in self.api_at_p135
                   if any(tag in r.name for tag in ("gimi", "tai_", "text_item", "omaf", "sample_aux"))]
        self.assertEqual(len(related), 46)
        for r in related:
            writer = r.name.startswith("heif_item_set_property_tai_")
            self.assertIn("docs/c-author.csv" if writer else "docs/annotations.csv", r.evidence.split())
            if r.name.startswith("heif_tai_") or r.group in {"sequences", "components"}:
                self.assertEqual((r.implementation, r.verification), ("已实现", "已验证"))
                self.assertIn("docs/c-abi-rust.csv", r.evidence.split())
            elif writer or r.name.startswith("heif_item_get_property_tai_"):
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
            elif r.kind == "C 函数":
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
                self.assertIn("docs/c-abi-rust.csv", r.evidence.split())
            else:
                self.assertEqual(r.implementation, "未实现")
        with (ROOT / "docs/annotations.csv").open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 40)
        for field, total in (("texts", 48), ("components", 12), ("tracks", 32),
                             ("samples", 128), ("timestamps", 120), ("nonempty_ids", 120), ("frames", 88)):
            self.assertEqual(sum(int(r[field]) for r in rows), total)
        for r in rows:
            self.assertEqual((r["rust"], r["libheif"], r["native_pixels"]), ("same",)*3)
        for codec, writer in product(("heic", "avif"), ("rust", "reference")):
            subset = [r for r in rows if (r["codec"], r["writer"]) == (codec, writer)]
            self.assertEqual(len(subset), 9 if writer == "rust" else 11)
            self.assertEqual({r["projection"] for r in subset if r["kind"] == "still"}, {"0", "1", "31", "255"})
            movies = [r for r in subset if r["kind"] == "sequence"]
            self.assertEqual({(r["variant"], r["requested"]) for r in movies},
                             set(product(("dense", "sparse"), ("interleaved", "contiguous"))))
            for r in movies:
                self.assertEqual(r["layout"], r["requested"] if writer == "rust" else "contiguous")

    def test_region_annotations_and_mask_readers(self):
        groups = {r.name: r for r in self.tables["features"]}
        self.assertEqual(groups["区域几何"].verification, "差异复现")
        self.assertEqual(groups["蒙版"].implementation, "部分实现")
        apis = [r for r in self.api_at_p135 if r.group == "regions"]
        self.assertEqual(len(apis), 36)
        self.assertEqual(Counter(r.implementation for r in apis), {"已实现": 14, "部分实现": 22})
        for r in apis:
            self.assertIn("docs/regions.csv", r.evidence.split())
            self.assertIn("benchmarks/c-api/annotations.c", r.evidence.split())
        cases = [r for r in self.tables["test-cases"] if r.group == "region"]
        self.assertEqual(len(cases), 9)
        self.assertEqual(sum(r.implementation == "已移植" for r in cases), 6)
        with (ROOT / "docs/regions.csv").open() as f:
            rows = list(csv.DictReader(f))
        modes = [("rust", "mski", 8), ("rust", "mski", 16), ("reference", "mski", 8)]
        expected = {(c, w, k, b, i) for c, (w, k, b), i in product(("heic", "avif"), modes, range(36))}
        expected.update((c, "rust", k, b, 0)
                        for c, k, b in product(("heic", "avif"), ("mono", "420"), (8, 10, 12)))
        self.assertEqual(len(rows), 228)
        self.assertEqual({(r["codec"], r["writer"], r["mask_kind"], int(r["mask_bits"]), int(r["mode"]))
                          for r in rows}, expected)
        for field, total in (("regions", 2052), ("items", 456), ("masks", 684), ("luma_samples", 634368)):
            self.assertEqual(sum(int(r[field]) for r in rows), total)
        for r in rows:
            for col in ("raw_geometry", "mask_samples", "pixel_map", "libheif_mode"):
                self.assertEqual(r[col], "exact")
            odd = int(r["mode"]) % 2 == 1
            self.assertEqual(r["mask_api"], "native-y-after-3003" if r["mask_kind"] == "420" else "direct")
            self.assertEqual(r["default_vs_libheif"], "quarter-turn" if odd else "same")
            self.assertEqual(r["pixel_y"], r["libheif_y"])
            self.assertEqual(r["pixel_x"] != r["libheif_x"], odd)

    def test_album_depth_representation_and_camera(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("多图与主图选择", "深度图", "相机模型", "动画独立封面", "序列编码", "元数据轨道", "轨道引用"):
            for path in ("docs/sequence-depth.csv", "docs/sequence-depth-public.csv",
                         "crates/heif-core/src/depth/sei.rs", "benchmarks/sequence/album.py"):
                self.assertIn(path, features[name].evidence.split())
        self.assertEqual(features["相机模型"].implementation, "部分实现")
        self.assertIn("外参", features["相机模型"].gap)
        self.assertIn("项目扩展", features["元数据轨道"].gap)
        with (ROOT / "docs/sequence-depth.csv").open() as f:
            rows = list(csv.DictReader(f))
        kinds = ["inverse-z", "disparity", "linear-z", "nonlinear"]
        keys = {(r["codec"], r["writer"], r["bits"], r["primary"], r["item_4"]) for r in rows}
        self.assertEqual(keys, set(product(("avif", "heic"), ("rust", "reference"),
                                           ("8", "10", "12"), ("1", "2", "3"), kinds)))
        self.assertEqual(len(rows), 144)
        for key, n in (("visible", 432), ("depth_items", 288), ("frames", 864),
                       ("depth_frames", 432), ("rust_seeks", 3456), ("distance_points", 2880)):
            self.assertEqual(sum(int(r[key]) for r in rows), n)
        for r in rows:
            k = kinds.index(r["item_4"])
            self.assertEqual(r["item_5"], kinds[(k+1) % 4])
            self.assertEqual(r["depth_track"], kinds[(k+2) % 4] if r["writer"] == "rust" else "")
            self.assertEqual(r["libheif_raw_calibration"], "exact" if r["depth_track"] else "")
            self.assertEqual(r["libheif_nonlinear_model"], "omitted" if k in (2, 3) else "")
            for field in ("native_planes", "timing", "intrinsics", "representation_fields", "rust_full_model"):
                self.assertEqual(r[field], "exact")
        with (ROOT / "docs/sequence-depth-public.csv").open() as f:
            public = list(csv.DictReader(f))
        self.assertEqual(len(public), 2)
        self.assertEqual(sum(int(r["y_samples"]) for r in public), 1192500)
        for r in public:
            self.assertEqual((r["raw_match"], r["calibration"]), ("exact", "absent"))

    def test_compressed_annotations_and_movie_edits(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("MIME 与 URI", "压缩"):
            self.assertEqual(features[name].implementation, "部分实现")
        for name in ("MIME 与 URI", "压缩", "蒙版", "文本", "区域几何", "动画独立封面", "元数据轨道", "原始样本", "GIMI", "TAI"):
            self.assertIn("P10.25", features[name].gap)
            self.assertIn("docs/annotation-updates.csv", features[name].evidence.split())
        with (ROOT / "docs/annotation-updates.csv").open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 104)
        self.assertTrue(all(r["rust"] == "exact" for r in rows))
        codecs = ("heic", "avif")
        masks = [r for r in rows if r["case"] == "mask"]
        kinds = ("coded", "iden", "grid", "iden-grid", "iovl")
        self.assertEqual({(r["codec"], r["source"], int(r["bits"]), r["variant"]) for r in masks},
                         set(product(codecs, codecs, (8, 10, 12), kinds)))
        self.assertEqual(sum(int(r["units"]) for r in masks), 344064)
        for r in masks:
            self.assertEqual(r["libheif"], "native-rgb" if r["variant"] == "iovl" else "mask")
        inline = [r for r in rows if r["case"] == "inline"]
        self.assertEqual({(r["codec"], r["variant"]) for r in inline},
                         set(product(codecs, ("deflate", "deflate-wide"))))
        for r in inline:
            self.assertEqual((r["libheif"], r["additional"]), ("empty-region", "zlib"))
        text = [r for r in rows if r["case"] == "text"]
        self.assertEqual({(r["codec"], r["source"], r["variant"]) for r in text},
                         set(product(codecs, ("rust", "reference"), ("identity", "deflate", "compress_zlib", "br"))))
        for r in text:
            self.assertEqual(r["additional"], "enabled-exact")
            self.assertEqual(r["libheif"], "exact" if r["variant"] == "identity" else "disabled")
        movies = [r for r in rows if r["case"].startswith("movie")]
        self.assertEqual(len(movies), 24)
        self.assertEqual(sum(int(r["units"]) for r in movies), 192)
        self.assertEqual(sum(r["case"] == "movie-cover" for r in movies), 8)
        for r in movies:
            self.assertEqual((r["libheif"], r["additional"]), ("exact", "pixels-exact"))

    def test_existing_public_movie_updates(self):
        with (ROOT / "docs/annotation-public.csv").open() as f:
            rows = list(csv.DictReader(f))
        with (ROOT / "docs/avif-sequence.csv").open() as f:
            expected = {(r["repository"], r["path"]) for r in csv.DictReader(f)}
        expected.add(("heic.fyi", "image-sequence.heics"))
        self.assertEqual({(r["repository"], r["path"]) for r in rows}, expected)
        self.assertEqual(len(rows), 12)
        for field, n in (("tracks", 19), ("samples", 460), ("shared_first", 10), ("track_items", 4)):
            self.assertEqual(sum(int(r[field]) for r in rows), n)
        for r in rows:
            self.assertEqual(r["packets"], "exact")
            missing = r["repository"] == "libavif" and "Chimera" in r["path"]
            self.assertEqual(r["libheif_gimi"], "no-pitm" if missing else "exact")

    def test_timed_depth_and_camera_coordinates(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("相机模型", "深度图", "序列编码", "元数据轨道", "轨道引用"):
            self.assertIn("P10.24", features[name].gap)
            for table in ("sequence-calibration", "camera-projection"):
                self.assertIn("docs/" + table + ".csv", features[name].evidence.split())
        pose_api = [r for r in self.tables["api"] if "camera_extrinsic_matrix" in r.name]
        self.assertEqual(len(pose_api), 9)
        for r in pose_api:
            self.assertIn("P13.5" if r.kind == "C 函数" else "P10.24", r.gap)
            self.assertEqual(r.implementation, "已实现" if r.kind == "C 函数" else "未实现")
            if r.kind == "扩展声明":
                self.assertIn("无导出标记", r.gap)
        with (ROOT / "docs/sequence-calibration.csv").open() as f:
            updates = list(csv.DictReader(f))
        self.assertEqual(len(updates), 24)
        self.assertEqual({(r["codec"], int(r["bits"]), int(r["offset"])) for r in updates},
                         set(product(("avif", "heic"), (8, 10, 12), range(4))))
        for r in updates:
            self.assertEqual([int(r[k]) for k in ("clock", "updates", "duration", "distance_points")],
                             [90000, 6, 16200, 32])
            for k in ("libheif_raw", "depth_pixels", "lookup", "export"):
                self.assertEqual(r[k], "exact")
        with (ROOT / "docs/camera-projection.csv").open() as f:
            poses = list(csv.DictReader(f))
        self.assertEqual(len(poses), 144)
        self.assertEqual({(r["codec"], r["writer"], int(r["mode"])) for r in poses},
                         set(product(("avif", "heic"), ("rust", "reference"), range(36))))
        self.assertEqual(sum(int(r["world_points"]) for r in poses), 390144)
        self.assertEqual({r["precision"] for r in poses}, {"16", "32"})
        for r in poses:
            for k in ("raw_pose", "libheif_rotation", "pixel_map"):
                self.assertEqual(r[k], "exact")
            self.assertEqual(int(r["world_points"]), int(r["width"]) * int(r["height"]))
            self.assertLess(float(r["max_abs_error"]), 1e-12)
            self.assertEqual(r["libheif_display_matrix"], "exact" if int(r["mode"]) in (0, 4, 8) else "different")

    def test_grid_decode_covers_heic_colour_alpha_and_gain_maps(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("网格解码", "旋转", "镜像", "图块并发"):
            with self.subTest(feature=name):
                row = features[name]
                self.assertEqual((row.implementation, row.verification, row.phase), ("部分实现", "局部验证", {"网格解码": "P19", "图块并发": "P19"}.get(name, "P8")))
                self.assertIn("HEIC Grid 主图", row.gap)
                self.assertIn("Alpha", row.gap)
                self.assertIn("crates/heif-heic/tests/hdr/alpha.rs", row.evidence.split())
                self.assertIn("RGB8", row.gap)
                self.assertIn("crates/heif-heic/tests/grid.rs", row.evidence.split())
        self.assertIn("dimg", features["网格解码"].gap)
        self.assertIn("crates/heif-core/tests/items/grid.rs", features["网格解码"].evidence.split())
        self.assertIn("icc_profile", features["ICC 配置"].gap)
        self.assertEqual(features["实验性平铺图"].implementation, "部分实现")
        params = {(r.group, r.name): r for r in self.tables["config"]}
        self.assertIn("1000", params["heif_security_limits", "max_number_of_tiles"].gap)
        self.assertIn("并发图块", params["heif_decoding_options", "num_codec_threads"].gap)
        self.assertEqual(params["CMakeLists.txt", "ENABLE_PARALLEL_TILE_DECODING"].implementation, "未实现")
        lib_threads = params["heif_decoding_options", "num_library_threads"]
        self.assertEqual(lib_threads.implementation, "部分实现")
        self.assertIn("没有独立行为", lib_threads.gap)
        codecs = {r.name: r for r in self.tables["codecs"] if r.kind == "解码"}
        self.assertIn("HEIC Grid", codecs["libde265"].gap)
        self.assertIn("Grid", codecs["dav1d"].gap)
        api = {r.name: r for r in self.api_at_p135}
        for name in ("image_handle_get_grid_image_tile_id", "image_handle_get_image_tiling",
                     "item_get_property_transform_rotation_ccw", "item_get_property_transform_mirror",
                     "context_set_max_decoding_threads", "image_handle_decode_image_tile", "context_encode_grid"):
            row = api["heif_" + name]
            expected = ("已实现", "已验证") if name.startswith("item_get_property_") else ("部分实现", "局部验证")
            self.assertEqual((row.implementation, row.verification), expected)
        for name in ("encode_grid", "add_grid_image", "add_image_tile", "add_overlay_image"):
            row = api["heif_context_" + name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn("docs/c-derived.csv", row.evidence.split())
        for case in self.tables["test-cases"]:
            if case.origin in ("tests/grid_tile_missing.cc#L433", "tests/grid_tile_missing.cc#L471"):
                self.assertEqual(case.implementation, "部分移植")
            elif case.group in ("grid_tile_missing", "parallel_grid_deadlock"):
                self.assertEqual(case.implementation, "未移植")

    def test_transformed_grid_writer_and_hdr(self):
        features = {r.name: r for r in self.tables["features"]}
        for name, term in (("方向写入", "finish_with_transforms"),
                           ("独立图块", "add_planar_tile_with_alpha"),
                           ("网格编码", "mux_iso_gain_map_grid_with_transforms")):
            item = features[name]
            self.assertIn(term, item.gap)
            self.assertEqual((item.implementation, item.verification), ("部分实现", "局部验证"))
            self.assertIn("docs/grid-writer.csv", item.evidence.split())
        self.assertIn("docs/grid-hdr.csv", features["网格解码"].evidence.split())
        options = {r.name: r for r in self.tables["config"] if r.group == "heif_encoding_options"}
        self.assertIn("from_exif_orientation", options["image_orientation"].gap)
        api = {r.name: r for r in self.tables["api"]}
        self.assertIn("concat_orientation", api["heif_orientation_concat"].gap)
        with (ROOT / "docs/grid-writer.csv").open(newline="") as f:
            data = list(csv.DictReader(f))
        self.assertEqual(len(data), 144)
        self.assertEqual(sum(int(r["tiles"]) for r in data), 576)
        self.assertEqual(sum(r["mdat_equal"] == "True" for r in data), 120)
        self.assertEqual(sum(r["source_alpha_equal"] == "True" for r in data), 72)
        self.assertEqual(sum(int(r["joint_alpha_depth_changes"]) for r in data), 8)
        self.assertEqual(sum(int(r["joint_alpha_samples"]) for r in data), 60264)
        for r in data:
            for key in ("layout_and_ids_equal", "planes_equal", "full_tiles_equal", "native_clipped_tiles_equal"):
                self.assertEqual(r[key], "True")
            if r["joint_clipped_tiles_equal"] == "False":
                self.assertEqual((r["variant"], r["joint_changed_depth"]), ("rotate-clap", "10"))
        with (ROOT / "docs/grid-hdr.csv").open(newline="") as f:
            hdr = list(csv.DictReader(f))
        keys = ("codec", "transfer", "gain_channels", "crop_left", "alpha_bits", "threads")
        self.assertEqual(len(hdr), 96)
        self.assertEqual({tuple(r[k] for k in keys) for r in hdr},
                         set(product(("heic", "avif"), ("sdr", "pq", "hlg"), ("1", "3"),
                                     ("10", "11"), ("", "12"), ("1", "4"))))
        for r in hdr:
            self.assertEqual((r["width"], r["height"], r["equal"]), ("144", "128", "True"))
            self.assertEqual(r["output"], "RGBA16" if r["alpha_bits"] else "RGB16")

    def test_grid_native_planes_and_transforms(self):
        features = {r.name: r for r in self.tables["features"]}
        for feature, term in (("HEIC 裁剪", "grid_crop"), ("AVIF 裁剪", "grid_crop"),
                              ("独立图块", "decode_tile_planar"), ("网格编码", "encode_grid_planar"),
                              ("网格解码", "decode_wide_like_libheif")):
            row = features[feature]
            self.assertIn(term, row.gap)
            self.assertIn("docs/grid-native.csv", row.evidence.split())
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
        cases = {r.origin: r for r in self.tables["test-cases"]}
        for line in (47, 58, 70):
            row = cases[f"tests/clap_zero_size.cc#L{line}"]
            self.assertEqual((row.implementation, row.verification), ("已移植", "已验证"))
            self.assertIn("crates/heif-core/tests/items/grid.rs", row.evidence.split())

        def read(name):
            with (ROOT / "docs" / name).open(newline="") as f:
                return list(csv.DictReader(f))

        opaque = read("grid-native.csv")
        alpha = read("grid-native-alpha.csv")
        for data, count, tiles in ((opaque, 300, 1232), (alpha, 12, 48)):
            self.assertEqual(len(data), count)
            self.assertEqual(sum(int(r["tiles"]) for r in data), tiles)
            for row in data:
                for field in ("layout_and_ids_equal", "planes_equal", "full_tiles_equal", "clipped_tiles_equal"):
                    self.assertEqual(row[field], "True", row)
                self.assertEqual(int(row["tiles"]), int(row["columns"]) * int(row["rows"]))
        self.assertEqual(len({(r["codec"], r["variant"], r["source"], r["bits"], r["transfer"])
                              for r in opaque}), 300)
        self.assertEqual(sum(r["wide_equal"] == "True" for r in opaque), 204)
        self.assertEqual(sum(r["bits"] != "8" and r["source"] != r["output"] for r in opaque), 76)
        for row in opaque:
            self.assertEqual(row["rgb8_equal"], "True")
            self.assertEqual(row["wide_equal"], "" if row["bits"] == "8" else "True")
            self.assertEqual(row["source_equal"], "True" if row["variant"] in ("plain", "incremental") else "")
        self.assertEqual(sum(r["bits"] != r["alpha_bits"] for r in alpha), 8)
        self.assertEqual(sum(r["premultiplied"] == "True" for r in alpha), 6)
        self.assertTrue(all(r["source_equal"] == r["association_equal"] == "True" for r in alpha))
        public = read("grid-native-official.csv")
        self.assertCountEqual([(r["repository"], r["path"]) for r in public],
                              [(r["mode"], r["path"]) for r in read("grid-official.csv")])
        self.assertEqual(sum(bool(r["alpha_bits"]) for r in public), 5)
        for row in public:
            self.assertEqual(row["planes_equal"], "True")
            self.assertEqual(row["threads_1_4_equal"], "True")
            self.assertEqual(row["alpha_equal"], "True" if row["alpha_bits"] else "")

    def test_coded_transforms_and_nested_images(self):
        features = {r.name: r for r in self.tables["features"]}
        for name, term, filename in (
            ("方向写入", "encode_with_orientation", "orientation"),
            ("HEIC 裁剪", "coded_transforms", "orientation"),
            ("AVIF 裁剪", "coded_transforms", "orientation"),
            ("身份派生图", "mux_derived_with_auxiliaries", "nested-aux"),
            ("叠加图", "mux_overlay_graph", "overlay-nested"),
        ):
            self.assertIn(term, features[name].gap)
            self.assertIn(f"docs/{filename}.csv", features[name].evidence.split())
        cases = {r.origin: r for r in self.tables["test-cases"]}
        for origin in ("tests/clap_zero_size.cc#L91", "tests/rotate_planes.cc#L101"):
            self.assertEqual(cases[origin].implementation, "已移植")
            self.assertEqual(cases[origin].verification, "已验证")

        def read(filename, count, checks):
            with (ROOT / "docs" / filename).open(newline="") as f:
                rows = list(csv.DictReader(f))
            self.assertEqual(len(rows), count)
            for codec in ("heic", "avif"):
                self.assertEqual(sum(r["codec"] == codec for r in rows), count // 2)
            for row in rows:
                for key in (*checks, "threads_1_4_equal"):
                    self.assertEqual(row[key], "True", (filename, key, row))
            return rows

        coded = read("orientation.csv", 384, ("properties_equal", "planes_equal", "packed_equal"))
        for variant in range(1, 9):
            self.assertEqual(sum(r["variant"] == str(variant) for r in coded), 42)
        for variant in ("rotate-first", "crop-first"):
            self.assertEqual(sum(r["variant"] == variant for r in coded), 24)
        self.assertEqual(sum(r["writer"] == "rust" for r in coded), 240)
        for row in coded:
            rust = row["writer"] == "rust"
            alpha = bool(row["alpha_bits"])
            for key, applicable in (("alpha_equal", alpha), ("rgb8_equal", not alpha),
                                    ("packets_equal", rust), ("source_y_equal", rust),
                                    ("source_alpha_equal", rust and alpha)):
                self.assertEqual(row[key], "True" if applicable else "", (key, row))

        aux = read("nested-aux.csv", 96, ("planes_equal", "packed_equal"))
        for transfer in ("sdr", "pq", "hlg"):
            self.assertEqual(sum(r["transfer"] == transfer for r in aux), 32)
        for channels in ("1", "3"):
            self.assertEqual(sum(r["gain_channels"] == channels for r in aux), 36)
        self.assertEqual(sum(r["alpha_bits"] == "12" for r in aux), 72)
        for row in aux:
            self.assertEqual(row["source_alpha_equal"], "True" if row["alpha_bits"] else "")
            for key in ("gain_equal", "hdr_equal"):
                self.assertEqual(row[key], "True" if row["gain_channels"] else "")

        graphs = read("overlay-nested.csv", 120, ("descriptor_equal", "graph_equal", "rgb8_equal"))
        self.assertEqual(sum(int(r["placements"]) for r in graphs), 1560)
        self.assertEqual(sum(r["writer"] == "rust" for r in graphs), 72)
        self.assertEqual(sum(r["levels"] == "3" for r in graphs), 60)
        for row in graphs:
            original = row["writer"] == "libheif"
            self.assertEqual(row["unmodified"], "both-reject-miaf-order" if original else "both-decode")
            self.assertEqual(bool(row["miaf_replaced_with"]), original)
            self.assertEqual(row["wide_equal"], "True" if row["bits"] != "8" else "")

    def test_overlay_inputs_auxiliary_graphs_and_crop(self):
        features = {r.name: r for r in self.tables["features"]}
        for name, term, table in (
            ("叠加图", "OverlayItem::Derived", "overlay-derived"),
            ("叠加图", "compose_linear", "overlay-gamut"),
            ("身份派生图", "mux_derived_with_graphs", "aux-graphs"),
            ("HEIC 裁剪", "crop_index", "gain-crop"),
            ("AVIF 裁剪", "crop_index", "gain-crop"),
            ("HEIC Apple 增益图解码", "derived_apple_gain_map", "gain-crop"),
        ):
            self.assertIn(term, features[name].gap)
            self.assertIn(f"docs/{table}.csv", features[name].evidence.split())

        def read(table, count, checks):
            with (ROOT / "docs" / f"{table}.csv").open(newline="") as f:
                rows = list(csv.DictReader(f))
            self.assertEqual(len(rows), count)
            self.assertEqual({r["codec"] for r in rows}, {"heic", "avif"})
            for r in rows:
                for key in (*checks, "threads_1_4_equal"):
                    self.assertEqual(r[key], "True", (table, key, r))
                for key, value in r.items():
                    if key.endswith("_equal") and value:
                        self.assertEqual(value, "True", (table, key, r))
            return rows

        placements = read("overlay-derived", 72, (
            "descriptor_equal", "layer_ids_equal", "packets_preserved", "rgb8_equal",
        ))
        self.assertEqual(sum(int(r["placements"]) for r in placements), 180)
        self.assertEqual(sum(r["wide_equal"] == "True" for r in placements), 48)
        graphs = read("aux-graphs", 192, ("planes_equal", "packed_equal"))
        self.assertEqual(sum(r["nested_auxiliaries"] == "both" for r in graphs), 48)
        self.assertEqual(sum(r["source_alpha_equal"] == "True" for r in graphs), 168)
        self.assertEqual(sum(r["hdr_equal"] == r["gain_equal"] == "True" for r in graphs), 168)
        crops = read("gain-crop", 94, ("gain_equal", "hdr_equal"))
        self.assertEqual(sum(r["metadata"] == "ISO" for r in crops), 78)
        self.assertEqual(sum(r["graph"] != "coded" for r in crops), 12)
        mixed = read("overlay-gamut", 216, ("rgb8_equal",))
        for target in ("1", "9", "12"):
            self.assertEqual(sum(r["target_primaries"] == target for r in mixed), 72)
        for r in mixed:
            for key in ("max_rgb16_error", "max_alpha16_error"):
                self.assertIn(int(r[key]), (0, 1))

    def test_overlay_cross_read(self):
        feature = next(r for r in self.tables["features"] if r.name == "叠加图")
        self.assertEqual((feature.implementation, feature.verification, feature.phase),
                         ("部分实现", "局部验证", "P19"))
        api = {r.name: r for r in self.api_at_p135}
        for row, term in ((feature, "SourceOver"), (api["heif_decode_image"], "OverlayDecoder"),
                          (api["heif_context_add_overlay_image"], "mux_overlay")):
            self.assertIn(term, row.gap)
            self.assertIn("docs/overlay.csv", row.evidence.split())
        with (ROOT / "docs/overlay.csv").open(newline="") as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 144)
        self.assertEqual(sum(int(r["layers"]) for r in rows), 384)
        self.assertEqual(sum(r["variant"] == "child-grid" for r in rows), 6)
        self.assertEqual(sum(r["bits"] != "8" for r in rows), 104)
        mixed = [r for r in rows if r["bits"] != r["second_bits"]]
        self.assertEqual(len(mixed), 24)
        self.assertEqual(sum(bool(r["alpha_bits"]) for r in mixed), 16)
        self.assertEqual(sum(bool(r["alpha_bits"]) and r["alpha_bits"] != r["second_bits"]
                             for r in rows), 28)
        for codec in ("heic", "avif"):
            subset = [r for r in rows if r["codec"] == codec]
            for writer, count in (("rust", 60), ("libheif", 12)):
                self.assertEqual(sum(r["writer"] == writer for r in subset), count)
            self.assertEqual({r["alpha"] for r in subset}, {"opaque", "straight", "premultiplied"})
            self.assertEqual({r["offset_bits"] for r in subset}, {"16", "32"})
        for r in rows:
            for field in ("descriptor_equal", "graph_equal", "rgb8_equal", "threads_1_4_equal"):
                self.assertEqual(r[field], "True")
            self.assertEqual(r["wide_equal"], "True" if r["bits"] != "8" else "")

    def test_derived_grid_and_identity(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("身份派生图", "网格解码", "网格编码", "独立图块"):
            row = features[name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn("docs/grid-derived.csv", row.evidence.split())
        for term in ("DerivedDecoder", "mux_derived", "不透明"):
            self.assertIn(term, features["身份派生图"].gap)
        api = {r.name: r for r in self.api_at_p135}
        for key, term in (("image_handle_decode_image_tile", "decode_item_tile_planar"),
                          ("image_handle_get_grid_image_tile_id", "item_tile_id"),
                          ("context_encode_grid", "mux_derived"), ("decode_image", "DerivedDecoder")):
            self.assertIn(term, api["heif_" + key].gap)
        with (ROOT / "docs/grid-derived.csv").open(newline="") as f:
            rows = list(csv.DictReader(f))
        variants = ("iden", "iden-chain", "iden-grid", "grid-mixed", "grid-repeated",
                    "grid-grid", "grid-iden-grid")
        profiles = (("400", "8"), ("420", "8"), ("420", "10"),
                    ("422", "12"), ("444", "10"), ("444", "12"))
        self.assertCountEqual(((r["codec"], r["variant"], (r["source"], r["bits"])) for r in rows),
                              product(("heic", "avif"), variants, profiles))
        self.assertEqual(sum(int(r["items"]) for r in rows), 348)
        self.assertEqual(sum(int(r["tiles"]) for r in rows), 492)
        for row in rows:
            for check in ("graph", "layout_and_ids", "planes", "full_tiles",
                          "clipped_tiles", "parallel", "rgb8"):
                self.assertEqual(row[check + "_equal"], "True")
            self.assertEqual(row["wide_equal"], "" if row["bits"] == "8" else "True")

    def test_random_grid_queries_and_writes(self):
        features = {r.name: r for r in self.tables["features"]}
        tiles = features["独立图块"]
        for term in ("GridDecoder", "GridEncoder::add_tile", "tile_id", "decode_visible_tile"):
            self.assertIn(term, tiles.gap)
        api = {r.name: r for r in self.api_at_p135}
        for name, term in (("image_handle_decode_image_tile", "decode_tile"),
                           ("image_handle_get_image_tiling", "GridDecoder"),
                           ("context_encode_grid", "encode_grid_rgba"),
                           ("context_add_image_tile", "GridEncoder::add_tile")):
            self.assertIn(term, api["heif_" + name].gap)
        for filename in ("grid-interop.csv", "grid-official.csv", "grid-libavif.csv"):
            self.assertIn("docs/" + filename, tiles.evidence.split())
        with (ROOT / "docs/grid-interop.csv").open(newline="") as f:
            data = list(csv.DictReader(f))
        with (ROOT / "docs/grid-official.csv").open(newline="") as f:
            public = list(csv.DictReader(f))
        for rows, total, count in ((data, 104, 624), (public, 11, 75)):
            self.assertEqual(len(rows), total)
            self.assertEqual(sum(int(r["tiles"]) for r in rows), count)
            for row in rows:
                self.assertEqual(row["layout_and_ids_equal"], "True")
                self.assertEqual(row["tile_pixels_equal"], "True")
                self.assertEqual(int(row["tiles"]), int(row["rows"]) * int(row["columns"]))
                difference = (row["mode"] == "odd" and int(row["orientation"]) > 1 and row["transform"] == "1")
                self.assertEqual(row["stitched_equals_full_ref"], str(not difference))
                if row["alpha"] == "rgb" and row["depth"] == "8":
                    self.assertEqual(row["compat_full_equal"], "True")
        self.assertCountEqual(((r["codec"], r["mode"], r["alpha"], r["quality"])
                               for r in data if r["writer"] == "rust"),
                              product(("heic", "avif"), ("serial", "parallel", "incremental"),
                                      ("rgb", "straight", "prem"), ("q80", "lossless")))
        self.assertCountEqual(((r["codec"], r["mode"], r["orientation"], r["transform"])
                               for r in data if r["writer"] == "libheif" and r["mode"] != "batch"),
                              product(("heic", "avif"), ("odd", "even"), "12345678", ("0", "1")))
        with (ROOT / "docs/grid-libavif.csv").open(newline="") as f:
            avif = list(csv.DictReader(f))
        self.assertEqual(len(avif), 18)
        for r in avif:
            self.assertEqual((r["chroma"], r["flags_equal"], r["rgb_max_abs"]), ("444", "True", "0"))
            if r["alpha"] != "rgb":
                self.assertEqual(r["alpha_equal"], "True")

    def test_background_composition_distinguishes_public_decode_and_rgb(self):
        config = {r.name: r for r in self.tables["config"] if r.group == "heif_color_conversion_options_ext"}
        for field in ("alpha_composition_mode", "checkerboard_square_size", "background_red", "background_green",
                      "background_blue", "secondary_background_red", "secondary_background_green", "secondary_background_blue"):
            row = config[field]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn("docs/alpha-background.csv", row.evidence.split())
        with (ROOT / "docs/alpha-background.csv").open(newline="") as f:
            data = list(csv.DictReader(f))
        self.assertCountEqual(((r["codec"], r["sampling"], r["bits"], r["premultiplied"], r["background"])
                               for r in data),
                              product(("heic", "avif"), ("400", "420", "422", "444"), ("8", "10", "12"),
                                      ("True", "False"), ("default", "solid", "checker", "zero")))
        for r in data:
            for key in ("rgba_equal", "source_over_equal", "rgb_operator_equal", "pipeline_equal"):
                self.assertEqual(r[key], "True")
            self.assertEqual(r["public_decode_equal"], str(r["sampling"] == "400"))
            bypass = r["sampling"] in ("422", "444") and r["bits"] == "8"
            self.assertEqual(r["public_same_as_none"], str(bypass))

    def test_apple_gain_map_decode_is_distinct_from_generic_hdr_and_c_abi(self):
        features = {r.name: r for r in self.tables["features"]}
        gain = features["HEIC Apple 增益图解码"]
        self.assertEqual((gain.implementation, gain.verification), ("已实现", "已验证"))
        self.assertIn("heif_aux_images.h", gain.origin)
        for term in ("decode_gain_map", "Y8", "半宽半高", "RGB16", "Rust 扩展", "ISO 21496-1"):
            self.assertIn(term, gain.gap)
        for evidence in ("crates/heif-core/tests/items/gain.rs", "crates/heif-heic/tests/hdr.rs"):
            self.assertIn(evidence, gain.evidence.split())
        for name in ("任意辅助图", "旋转", "镜像", "网格解码", "XMP"):
            row = features[name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn("Apple", row.gap)
        self.assertIn("HDRGainMapHeadroom", features["XMP"].gap)
        self.assertIn("未压缩 Apple XMP", features["XMP"].gap)
        self.assertIn("图注", features["压缩"].gap)
        self.assertEqual(features["HDR 转 SDR"].implementation, "部分实现")
        self.assertEqual(features["元数据块"].implementation, "部分实现")
        options = {r.name: r for r in self.tables["config"] if r.group == "heif_decoding_options"}
        self.assertEqual(options["convert_hdr_to_8bit"].implementation, "部分实现")
        self.assertEqual(options["ignore_transformations"].implementation, "部分实现")
        api = {r.name: r for r in self.api_at_p135}
        for name, term in (("image_handle_get_auxiliary_image_handle", "decode_gain_map"),
                           ("image_handle_get_metadata", "HDRGainMapHeadroom"),
                           ("decode_image", "Rust 扩展")):
            row = api["heif_" + name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn(term, row.gap)
        codecs = {r.name: r for r in self.tables["codecs"] if r.kind == "解码"}
        self.assertIn("Apple 增益图", codecs["libde265"].gap)
        self.assertNotIn("Apple 增益图", codecs["dav1d"].gap)

    def test_iso_gain_maps_are_scoped_rust_extensions(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("图像引用", "旋转", "镜像", "网格解码", "图块并发"):
            row = features[name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn("ISO 21496-1", row.gap)
        refs = features["图像引用"]
        for term in ("iso_gain_map", "parse_tmap", "tmap", "dimg"):
            self.assertIn(term, refs.gap)
        self.assertIn("crates/heif-core/tests/items/iso.rs", refs.evidence.split())
        grid = features["网格解码"]
        for term in ("decode_iso_gain_map", "Y8", "decode_iso_hdr", "等大", "半宽半高", "四分之一宽高", "三星 HDR", "4:2:0", "Y 平面", "RGB16"):
            self.assertIn(term, grid.gap)
        self.assertIn("crates/heif-heic/tests/hdr.rs", grid.evidence.split())
        for fn in ("decode_iso_gain_map", "decode_iso_hdr"):
            self.assertIn(fn + "_with_threads", features["图块并发"].gap)
        api = {r.name: r for r in self.api_at_p135}
        for name in ("heif_context_get_item_references", "heif_decode_image"):
            row = api[name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn("ISO 21496-1", row.gap)
        for name in ("heif_image_handle_get_auxiliary_image_handle", "heif_image_handle_get_metadata"):
            self.assertNotIn("iso_gain_map", api[name].gap)
        self.assertFalse(any("decode_iso_" in name for name in api))
        codecs = {r.name: r for r in self.tables["codecs"] if r.kind == "解码"}
        self.assertIn("ISO 21496-1", codecs["libde265"].gap)
        self.assertIn("ISO 21496-1", codecs["dav1d"].gap)
        options = {r.name: r for r in self.tables["config"] if r.group == "heif_decoding_options"}
        self.assertIn("decode_iso_hdr", options["convert_hdr_to_8bit"].gap)
        self.assertIn("decode_iso_hdr_with_threads", options["num_library_threads"].gap)
        self.assertEqual(options["num_library_threads"].implementation, "部分实现")
        overview = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("heic-iso.zh-CN.md", "不计入上游功能和 C API 数量", "三组参数用 RGB8",
                     "use_base_colour_space = 1", "0 < H ≤ 7", "[-32, 32]"):
            self.assertIn(term, overview)

    def test_avif_iso_uses_av1_and_preserves_api_boundaries(self):
        features = {r.name: r for r in self.tables["features"]}
        for key, term in (("增益图封装", "altr"), ("增益图解码", "iso_primary_grid"),
                          ("HDR 合成", "decode_iso_hdr_with_options")):
            row = features["AVIF ISO " + key]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn(term, row.gap)
            for path in ("crates/heif-avif/tests/gain.rs", "benchmarks/avif-gain/run.py",
                         "benchmarks/avif-gain/seine.py", "docs/avif-gain.zh-CN.md",
                         "benchmarks/avif-gain/check-libavif.py", "docs/avif-libavif.csv"):
                self.assertIn(path, row.evidence.split())
        for key, term in (("增益图解码", "decode_iso_gain_map_rgb10_with_threads"),
                          ("HDR 合成", "RGB10 仅支持独立等大增益图")):
            row = features["AVIF ISO " + key]
            self.assertIn(term, row.gap)
            for path in ("crates/native/hdr/rgb10.rs", "benchmarks/avif-gain/public.py",
                         "benchmarks/avif-gain/official.py", "docs/avif-official.csv"):
                self.assertIn(path, row.evidence.split())
        self.assertNotIn("缺 AVIF", features["网格解码"].gap)
        self.assertNotIn("缺 AVIF", features["网格编码"].gap)

    def test_avif_item_selection_is_independent_of_track_decoding(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("AVIF 解码", "AV1 配置", "网格解码"):
            for path in ("docs/avif-selection.csv", "benchmarks/avif-gain/selection.py"):
                self.assertIn(path, features[name].evidence.split())
        self.assertIn("avis_still", features["AVIF 解码"].gap)
        self.assertIn("decode_item_planar_at_operating_point", features["AV1 配置"].gap)
        self.assertNotIn("docs/avif-selection.csv", features["逐帧解码"].evidence.split())

    def test_avif_sequence_evidence_and_boundaries(self):
        features = {r.name: r for r in self.ports["features"]}
        for name in ("轨道和时基", "原始样本", "逐帧解码", "轨道引用"):
            row = features[name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            for path in ("docs/avif-edits.csv", "docs/avif-delay.csv", "benchmarks/avif-gain/playback.py",
                         "crates/heif-core/src/sequence/edits.rs", "docs/avif-sequence.csv", "docs/avif-tracks.csv", "docs/avif-seek.csv",
                         "benchmarks/avif-gain/seek.rs", "benchmarks/avif-gain/seek.py",
                         "benchmarks/avif-gain/sequence.py", "crates/heif-core/tests/sequence.rs"):
                self.assertIn(path, row.evidence.split())
        for text in ("95 帧", "Android", "libavif", "107 帧 Alpha", "5 帧深度", "三方报错"):
            self.assertIn(text, features["逐帧解码"].gap)
        for text in ("SequenceCursor", "seek_frame", "seek_timestamp", "330 个位置", "回退"):
            self.assertIn(text, features["逐帧解码"].gap)
        self.assertIn("crates/heif-avif/src/native/sequence/seek.rs", features["逐帧解码"].evidence.split())
        self.assertIn("sample_at_pts", features["轨道和时基"].gap)
        self.assertIn("sync_decoder_input", features["原始样本"].gap)
        self.assertIn("nearest_sync_sample", features["轨道引用"].gap)
        self.assertIn("tref/auxl", features["轨道引用"].gap)
        self.assertIn("315 个颜色样本", features["原始样本"].gap)
        options = {r.name: r for r in self.ports["config"] if r.group == "heif_decoding_options"}
        edits = options["ignore_sequence_editlist"]
        self.assertEqual((edits.implementation, edits.verification), ("部分实现", "局部验证"))
        self.assertIn("with_playback", edits.gap)
        self.assertIn("SequenceOptions.ignore_edit_list", edits.gap)
        self.assertIn("frame_delay", features["逐帧解码"].gap)
        self.assertIn("frame_at_pts", features["轨道和时基"].gap)
        self.assertIn("sample_index", features["原始样本"].gap)
        self.assertIn("空白区间", features["轨道引用"].gap)
        self.assertEqual(features["元数据轨道"].implementation, "部分实现")
        api = {r.name: r for r in self.ports["api"]}
        for name in ("heif_track_decode_next_image", "heif_image_get_duration",
                     "heif_track_get_timescale", "heif_raw_sequence_sample_get_data",
                     "heif_track_get_number_of_repetitions", "heif_track_has_alpha_channel",
                     "heif_track_get_auxiliary_info_type", "heif_track_get_references_from_track"):
            self.assertEqual((api[name].implementation, api[name].verification), ("已实现", "已验证"))
            self.assertIn("docs/c-sequences.csv", api[name].evidence.split())
            self.assertIn("docs/avif-sequence.csv", api[name].evidence.split())
        cases = {r.origin:r for r in self.ports["test-cases"]}
        for suite, lines in (("sequence_no_decoder_output", (277, 371, 493)),
                             ("sequence_timing_overflow", (53, 116, 166))):
            for line in lines:
                case = cases[f"tests/{suite}.cc#L{line}"]
                self.assertEqual((case.implementation, case.verification), ("部分移植", "局部验证"))
                self.assertIn("crates/heif-avif/tests/sequence.rs", case.evidence.split())
        self.assertEqual(cases["tests/sequence_no_decoder_output.cc#L345"].phase, "P11")
        self.assertEqual(cases["tests/sequence_timing_overflow.cc#L212"].implementation, "部分移植")
        vfr = cases["tests/sequence_vfr_durations.cc#L197"]
        self.assertEqual((vfr.implementation, vfr.verification), ("已移植", "已验证"))
        self.assertIn("docs/sequence-vfr-rgb.csv", vfr.evidence.split())

    def test_sequence_profiles_and_upstream_mapping(self):
        def read(name):
            with (ROOT / "docs" / ("sequence-" + name + ".csv")).open() as f:
                return list(csv.DictReader(f))

        copies = read("option-copy")
        self.assertEqual(len(copies), 30)
        self.assertEqual({(int(r["dst"]), r["src"]) for r in copies},
                         set(product(range(5), ("null", "0", "1", "2", "3", "4"))))
        for r in copies:
            self.assertEqual(r["result"], "same")
            v = min(int(r["dst"]), 0 if r["src"] == "null" else int(r["src"]))
            self.assertEqual(r["profile"], str(int(1 <= v <= 3)))
            self.assertEqual(r["alpha"], "0" if v in (2, 3) else "1")
            self.assertEqual(r["kind"], "2" if v == 3 else "0")

        files = read("profiles")
        modes = ("null default v1 v2 drop video image-on-video intra bounded "
                 "unrestricted limited average nearest").split()
        self.assertEqual(len(files), 156)
        self.assertEqual({(r["codec"], r["writer"], r["depth"], r["mode"]) for r in files},
                         set(product(("avif", "heic"), ("reference", "rust"), ("8", "10", "12"), modes)))
        for r in files:
            mode = r["mode"]
            self.assertEqual((r["readers"], r["frames"]), ("same", "7"))
            self.assertEqual(r["handler"], "vide" if mode in ("video", "image-on-video") else "pict")
            self.assertEqual(r["alpha"], str(int(mode in ("null", "default", "v1"))))
            self.assertEqual(r["nclx"], "1 13 6 0" if mode == "limited" else "1 13 6 1")
            self.assertEqual(int(r["max_writer_delta"]) != 0, mode in ("limited", "nearest"))
            if mode == "bounded":
                self.assertEqual(r["sync"], "0 4")
            if mode == "intra" or (r["codec"] == "heic" and r["depth"] in ("10", "12")
                                    and mode not in ("bounded", "unrestricted")):
                self.assertEqual(r["sync"], "0 1 2 3 4 5 6")
        sync = {(r["codec"], r["depth"], r["mode"], r["writer"]): r["sync"] for r in files}
        self.assertEqual({(c, d, m) for (c, d, m, w), points in sync.items()
                          if w == "rust" and points != sync[c, d, m, "reference"]},
                         {("heic", "8", "unrestricted")})
        reordered = read("reordered-vfr")
        self.assertEqual(len(reordered), 6)
        self.assertEqual({(r["writer"], r["depth"]) for r in reordered},
                         set(product(("reference", "rust"), ("8", "10", "12"))))
        for r in reordered:
            self.assertEqual(r["reference_pixels"], "same")
            self.assertEqual(r["reference_ticks"] == r["source_ticks"], r["writer"] == "rust")
            self.assertEqual(r["rust"], "same" if r["writer"] == "rust" else "rejected-order")

        upstream = read("upstream")
        cases = {r.origin: r for r in self.ports["test-cases"]}
        keys = {f"tests/{r['suite']}.cc#L{r['line']}" for r in upstream}
        self.assertEqual(len(keys), 45)
        self.assertEqual(keys, {k for k, r in cases.items() if "P10.26" in r.gap})
        self.assertEqual({(r["suite"], r["line"]) for r in upstream if r["libheif"] == "skipped"},
                         {("sequence_vfr_durations", "240"), ("sequence_vvc_decoder_latency", "126")})
        self.assertEqual(sum(r["libheif"] == "passed" for r in upstream), 43)
        for state, n in (("已移植", 26), ("部分移植", 19), ("未移植", 0)):
            self.assertEqual(sum(cases[k].implementation == state for k in keys), n)
        for item in upstream:
            case = cases[f"tests/{item['suite']}.cc#L{item['line']}"]
            self.assertEqual(item["name"], case.name)
            self.assertIn("docs/sequence-upstream.csv", case.evidence.split())
            if item["libheif"] == "skipped":
                if item["suite"] == "sequence_vfr_durations":
                    self.assertEqual(case.verification, "已验证")
                    self.assertIn("docs/decoder-interop.csv", case.evidence.split())
                else:
                    self.assertEqual(item["suite"], "sequence_vvc_decoder_latency")
                    self.assertEqual(case.verification, "已验证")
                    self.assertIn("docs/vvc-latency.csv", case.evidence.split())
            if case.implementation == "未移植" and case.group != "sequence_vfr_durations":
                self.assertEqual(case.phase, "P11")

    def test_p10_report_inventory(self):
        docs = ROOT / "docs"
        with (docs / "p10-regression.csv").open() as f:
            manifest = list(csv.DictReader(f))
        self.assertEqual(len(manifest), 50)
        self.assertEqual(len({r["file"] for r in manifest}), len(manifest))
        self.assertEqual({r["phase"] for r in manifest}, {"corpus"} | {f"P10.{i}" for i in range(1, 28)})
        self.assertEqual(sum(int(r["rows"]) for r in manifest), 4085)
        for r in manifest:
            path = docs / r["file"]
            self.assertEqual(path.parent, docs)
            self.assertEqual(sha256(path.read_bytes()).hexdigest(), r["sha256"], path)
            with path.open(newline="") as f:
                self.assertEqual(len(list(csv.DictReader(f))), int(r["rows"]), path)

    def test_p10_root_cases_and_branches(self):
        cases = {r.origin: r for r in self.tables["test-cases"]}
        covered = set()
        results = Counter()
        for name in ("sequence-upstream.csv", "sequence-upstream-additional.csv"):
            with (ROOT / "docs" / name).open() as f:
                for row in csv.DictReader(f):
                    key = f"tests/{row['suite']}.cc#L{row['line']}"
                    self.assertNotIn(key, covered)
                    covered.add(key)
                    case = cases[key]
                    self.assertEqual(case.name, row["name"])
                    self.assertIn(f"docs/{name}", case.evidence.split())
                    results[row["libheif"]] += 1
        self.assertEqual(results, {"passed": 62, "skipped": 2})
        self.assertEqual({k for k, r in cases.items() if r.phase == "P10"},
                         {k for k in covered if cases[k].phase == "P10"})
        self.assertEqual({k for k in covered if cases[k].phase == "P11"}, {
            "tests/sequence_no_decoder_output.cc#L321", "tests/sequence_no_decoder_output.cc#L345",
            "tests/uncompressed_sequence_odd_chroma.cc#L309", "tests/uncompressed_sequence_tiles.cc#L337",
            "tests/sequence_vvc_decoder_latency.cc#L126",
        })
        self.assertEqual(Counter(cases[k].implementation for k in covered),
                         {"已移植": 33, "部分移植": 30, "未移植": 1})
        branches = [r for r in self.tables["test-details"] if r.phase == "P10"]
        self.assertEqual(Counter(r.implementation for r in branches),
                         {"已移植": 12, "部分移植": 2})
        for r in branches:
            self.assertIn("docs/p10-regression.zh-CN.md", r.evidence.split())
            if r.group == "sequence_vfr_durations":
                self.assertEqual((r.implementation, r.verification), ("已移植", "已验证"))
                self.assertIn("docs/decoder-interop.csv", r.evidence.split())
        for r in self.tables["features"]:
            if r.phase == "P10":
                self.assertIn("docs/p10-regression.csv", r.evidence.split())

    def test_p11_codec_upstream_and_native_cross_read(self):
        with (ROOT / "docs/codec-upstream.csv").open() as f:
            suites = list(csv.DictReader(f))
        names = {r["suite"] for r in suites}
        self.assertEqual(names, {"avc_box", "encode_htj2k", "encode_jpeg2000",
                                "ffmpeg_decode_bitdepth", "inband_coded_size_limit", "jpeg2000",
                                "jpeg2000_openjpeg_grid_limit", "jpeg2000_signed_components"})
        self.assertEqual(len(suites), 8)
        for key, expected in (("roots", 60), ("details", 17), ("executions", 73),
                              ("assertions", 702), ("reader_calls", 14)):
            self.assertEqual(sum(int(r[key]) for r in suites), expected)
        for r in suites:
            self.assertEqual(r["libheif_1_23_7"], "passed")
            self.assertEqual(len(r["inputs_sha256"]), 64 if int(r["reader_calls"]) else 0)
        for table, key, expected in (("test-targets", None, 44), ("test-cases", "roots", 211),
                                     ("test-details", "details", 81)):
            p11 = [r for r in self.ports[table] if r.phase == "P11"]
            self.assertEqual(len(p11), expected)
            relevant = [r for r in self.ports[table] if (r.group if key else r.name) in names]
            self.assertEqual(Counter(r.group if key else r.name for r in relevant),
                             Counter({s["suite"]: int(s[key]) if key else 1 for s in suites}))
            for r in p11 + relevant:
                self.assertEqual((r.implementation, r.verification), ("已移植", "已验证"), r.origin)
            for r in relevant:
                self.assertIn("docs/codec-upstream.csv", r.evidence.split())

        with (ROOT / "docs/codec-cross-read.csv").open() as f:
            reads = list(csv.DictReader(f))
        self.assertEqual(len({r["file"] for r in reads}), 12)
        self.assertEqual(Counter((r["decoder"], r["chroma"], int(r["depth"])) for r in reads),
                         Counter([("openjpeg", "444", 8)] * 4 +
                                 list(product(["ffmpeg"], ["mono", "444"], [8, 10, 12, 16]))))
        self.assertEqual(sum(int(r["plane_bytes"]) for r in reads), 9523200)
        self.assertEqual(sum(int(r["packet_bytes"]) for r in reads), 96994)
        for r in reads:
            self.assertEqual(int(r["rust_bytes"]) - int(r["libheif_bytes"]), 16)
            self.assertEqual((r["codestream"], r["libheif_reads_rust"], r["rust_reads_libheif"]),
                             ("exact", "exact", "exact"))
            for key in ("packet_sha256", "planes_sha256"):
                self.assertRegex(r[key], "^[0-9a-f]{64}$")

    def test_p11_parameter_coverage(self):
        def read(name):
            with (ROOT / "docs" / (name + ".csv")).open() as stream:
                return list(csv.DictReader(stream))

        rows = [r for r in self.tables["config"] if r.phase == "P11"]
        self.assertEqual(Counter(r.implementation for r in rows),
                         {"已实现": 49, "部分实现": 18, "未实现": 1})
        self.assertEqual({(r.group, r.name) for r in rows if r.verification == "上游停用"},
                         {("svt", "chroma")})
        for r in rows:
            self.assertTrue(r.gap.startswith(("P11.11 ", "P11.12 ", "P12.5 ")))
            self.assertIn("docs/backend-parameters.zh-CN.md", r.evidence.split())
        switches = read("backend-switches")
        self.assertEqual({r["switch"] for r in switches},
                         {r.name for r in rows if r.kind == "构建配置"})
        self.assertEqual(Counter(r["comparison"] for r in switches),
                         {"matching-default": 8, "different-default": 2, "per-crate": 1,
                          "coupled": 4, "built-in": 1, "standalone": 1})
        self.assertEqual({r["switch"] for r in switches if r["comparison"] == "different-default"},
                         {"WITH_X264", "WITH_AOM_DECODER"})

        registered = set()
        for prefix, descriptors, matches in (("backend", 38, 306), ("svt4", 10, 88),
                                             ("openjph-extended", 9, 51)):
            schema = read(prefix + "-parameters")
            values = read(prefix + "-values")
            keys = {(r["encoder"], r["name"]) for r in schema}
            self.assertEqual(len(keys), descriptors)
            self.assertLessEqual(keys, {(r["encoder"], r["name"]) for r in values})
            self.assertEqual(Counter(r["verdict"] for r in values),
                             {"same": matches})
            for r in values:
                if r["encoder"] == "svt" and r["name"] == "chroma":
                    self.assertEqual(r["status"], "unsupported")
            self.assertEqual(("svt", "lossless") in keys, prefix == "svt4")
            self.assertEqual(("openjph", "tlm_marker") in keys, prefix == "openjph-extended")
            registered.update(keys)
        self.assertEqual(registered | {("svt", "chroma")},
                         {(r.group, r.name) for r in rows if r.kind == "编码器参数"})
        parts = read("openjph-tile-parts")
        self.assertEqual(len(parts), 16)
        self.assertEqual({(r["progression"], r["tlm_marker"], r["tilepart_division"]) for r in parts},
                         set(product(["RLCP", "CPRL"], ["0", "1"], ["none", "resolution", "component", "both"])))
        for r in parts:
            self.assertEqual((r["equal"], r["TLM_count"]), ("true", r["tlm_marker"]))
        copies = read("unci-copy")
        self.assertEqual(Counter(r["structure"] for r in copies), {"parameters": 10, "options": 17})
        self.assertTrue(all(r["verdict"] == "same" for r in copies))
        self.assertEqual(Counter(r["pixels"] for r in read("unci-options")),
                         {"exact": 20, "both-rejected": 3})
        av1 = read("av1-encoded-parameters")
        self.assertEqual(Counter(r["version"] for r in av1), {"0.7.1": 7, "2.3.0": 7, "4.3.0": 9})
        self.assertEqual([(r["plugin"], r["options"]) for r in av1
                          if r["item_identical"] != "true" or r["decoded_identical"] != "true"],
                         [])
        self.assertEqual({r["version"] for r in av1 if r["rust_decoded_matches_source"] == "true"},
                         {"4.3.0"})


    def test_p11_build_profiles(self):
        with (ROOT / "docs/backend-builds.csv").open() as stream:
            builds = list(csv.DictReader(stream))
        switches = {r.name for r in self.tables["config"]
                    if r.phase == "P11" and r.kind == "构建配置"}
        self.assertEqual(len(switches), 17)
        self.assertEqual(len(builds), 88)
        self.assertEqual(len({(r["switch"], r["package"], r["scenario"]) for r in builds}), 88)
        for scenario, planned in [("minimal", 0), ("default", 3), ("explicit", 17), ("missing", 2)]:
            rows = [r for r in builds if r["scenario"] == scenario]
            self.assertEqual(Counter(r["switch"] for r in rows),
                             {k: 6 if k == "WITH_FFMPEG_DECODER" else 1 for k in switches})
            self.assertEqual(len({r["switch"] for r in rows if r["upstream_link_plan"] == "planned"}),
                             planned)
            if scenario == "missing":
                self.assertEqual(Counter(r["cargo_result"] for r in rows), {"rejected": 20, "n/a": 2})
                self.assertEqual({r["switch"] for r in rows if not r["withheld"]},
                                 {"WITH_WEBCODECS", "WITH_UNCOMPRESSED_CODEC"})
            else:
                self.assertTrue(all(r["cargo_result"] == "checked" for r in rows))
        self.assertEqual(Counter(r["runtime"] for r in builds if r["scenario"] == "explicit"),
                         {"loaded": 10, "available": 10, "built-in": 1, "wasm-checked": 1})

    def test_p11_ordered_parameters(self):
        with (ROOT / "docs/backend-values.csv").open() as stream:
            rows = [r for r in csv.DictReader(stream) if r["encoder"] == "uncompressed"]
        self.assertEqual(Counter(r["has_default"] for r in rows), {"1": 7, "0": 4})
        for r in rows:
            self.assertEqual(r["has_default"] == "1", r["name"] == "interleave")
            self.assertEqual((r["before"], r["status"], r["after"]),
                             ("!unsupported", "unsupported", "!unsupported"))
        with (ROOT / "docs/x264-parameters.csv").open() as stream:
            rows = list(csv.DictReader(stream))
        self.assertEqual(len(rows), 56)
        self.assertEqual(Counter(r["mode"] for r in rows if r["vcl_equal"] == "true"),
                         {"still": 39, "sequence": 3})
        self.assertEqual({r["settings"] for r in rows if r["reference"] != r["rust"]},
                         {"x264:interlaced=1", "x264:fake-interlaced=1"})
        self.assertEqual(Counter(r["rust"] for r in rows),
                         {"ok": 42, "unsupported": 8, "invalid": 1, "encode-error": 3, "progressive-only": 2})
        for r in rows:
            self.assertEqual(r["reference"], "ok" if r["rust"] == "progressive-only" else r["rust"])
            self.assertEqual(r["vcl_equal"], "true" if r["rust"] == "ok" else "")

    def test_p11_encoder_chroma(self):
        with (ROOT / "docs/encoder-chroma.csv").open() as stream:
            rows = list(csv.DictReader(stream))
        self.assertEqual(Counter(r["pattern"] for r in rows), {"ramp": 336, "rounding": 2})
        self.assertEqual({((int(r["width"]), int(r["height"])), r["input"], r["depth"], r["matrix"],
                           r["full_range"], r["preferred_only"]) for r in rows if r["pattern"] == "ramp"},
                         set(product([(64, 40), (65, 35)], ["420", "422"], ["8", "10", "12"],
                                     "1245679", "01", "01")))
        self.assertEqual({r["matrix"] for r in rows if r["pattern"] == "rounding"}, {"2", "6"})
        for r in rows:
            self.assertEqual(r["output"], "422" if r["input"] == "420" else "420")
            if r["preferred_only"] == "1":
                self.assertEqual((r["libheif_preserves_y"], r["rust_preserves_y"]), ("true", "true"))
            edge = (r["width"], r["input"], r["preferred_only"]) == ("65", "420", "1")
            self.assertEqual(r["check"], "corner-checked" if edge else "exact")
            self.assertEqual(r["planes_equal"] == "true",
                             r["libheif_planes_sha256"] == r["rust_planes_sha256"])
            if not edge:
                self.assertEqual((r["planes_equal"], r["packet_equal"]), ("true", "true"))
                self.assertEqual(r["libheif_bytes"], r["rust_bytes"])

    def test_p11_backend_plan(self):
        rows = [r for r in self.tables["codecs"] if r.phase == "P11"]
        self.assertEqual(Counter(r.kind for r in rows), {"解码": 15, "编码": 10})
        self.assertEqual(Counter(r.gap.split("。")[1].split()[0] for r in rows),
                         {f"P11.{i}": n for i, n in enumerate((3, 3, 2, 6, 3, 4, 3, 1), 1)})
        connected = {("AVIF", "libaom"), ("AVIF", "ffmpeg"), ("HEIC", "ffmpeg"),
                     ("JPEG", "ffmpeg"), ("JPEG", "libjpeg(-turbo)"), ("uncompressed", "built-in"),
                     ("JPEG2000", "OpenJPEG"), ("JPEG2000", "ffmpeg"), ("HTJ2K", "OpenJPH"),
                     ("HTJ2K", "OpenJPEG"), ("HTJ2K", "ffmpeg"),
                     ("AVC", "x264"), ("AVC", "openh264"), ("AVC", "ffmpeg"),
                     ("VVC", "vvdec"), ("VVC", "ffmpeg"), ("VVC", "vvenc"), ("VVC", "uvg266"),
                     ("AVIF", "rav1e"), ("AVIF", "svt-av1"), ("HEIC", "kvazaar"), ("HEIC", "WebCodecs")}
        self.assertEqual(sum(r.implementation == "部分实现" for r in rows), 25)
        self.assertEqual({(r.group, r.name) for r in rows if r.implementation == "部分实现"}, connected)
        for r in rows + [r for r in self.tables["features"] if r.phase == "P11"]:
            if r.group == "uncompressed" or r.name in ("非压缩图像", "多分量图像"):
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
                self.assertIn("docs/uncompressed-interop.csv", r.evidence.split())
            elif "WebCodecs" in (r.name, r.group):
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
                self.assertIn("docs/webcodecs.csv", r.evidence.split())
                self.assertIn("docs/web-playback.csv", r.evidence.split())
            elif r.name in ("rav1e", "svt-av1", "kvazaar"):
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
                self.assertIn("docs/alt-interop.csv", r.evidence.split())
                self.assertIn("docs/alt-lossless.csv", r.evidence.split())
            elif r.group == "VVC" or r.name == "VVC":
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
                self.assertIn("docs/vvc-interop.csv", r.evidence.split())
                self.assertIn("docs/vvc-latency.csv", r.evidence.split())
            elif r.group == "AVC" or r.name == "AVC":
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
                self.assertIn("docs/avc-interop.csv", r.evidence.split())
                self.assertIn("docs/avc-reorder.csv", r.evidence.split())
            elif r.group in ("JPEG2000", "HTJ2K") or r.name in ("JPEG 2000", "HTJ2K"):
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
                self.assertIn("docs/j2k-interop.csv", r.evidence.split())
            elif r.group == "JPEG" or r.name == "JPEG":
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
                self.assertIn("docs/jpeg-interop.csv", r.evidence.split())
            elif (r.group, r.name) in connected or r.name == "替代后端":
                self.assertEqual((r.implementation, r.verification), ("部分实现", "局部验证"))
                self.assertIn("docs/decoder-interop.csv", r.evidence.split())
            else:
                self.assertEqual((r.implementation, r.verification), ("未实现", "未验证"))
            self.assertIn("docs/p11-plan.zh-CN.md", r.evidence.split())

    def test_webcodecs_browser_vs_native(self):
        def read(name):
            with (ROOT / "docs" / (name + ".csv")).open(encoding="utf-8") as f:
                return list(csv.DictReader(f))

        cfg, = [r for r in self.tables["config"] if r.name == "WITH_WEBCODECS"]
        self.assertEqual((cfg.implementation, cfg.verification), ("部分实现", "局部验证"))
        native = {r["case"]: r for r in read("web-native")}
        self.assertEqual((len(native), sum(int(r["frames"]) for r in native.values())), (9, 56))
        self.assertTrue(all(r["libheif_ffmpeg"] == r["pts_us"] == "exact" for r in native.values()))
        cases = read("webcodecs")
        profiles = ("chromium", "firefox", "firefox-h265")
        prefs = ("prefer-hardware", "prefer-software", "no-preference")
        self.assertCountEqual([(r["browser"], r["hardwareAcceleration"], r["case"]) for r in cases],
                              product(profiles, prefs, native))
        for r in cases:
            enabled = r["browser"] == "firefox-h265"
            self.assertEqual(r["status"], "supported" if enabled else "unsupported")
            self.assertEqual(r["outcome"], "decoded" if enabled else "unsupported")
            self.assertEqual(r["frames"], native[r["case"]]["frames"] if enabled else "0")
            if enabled and r["kind"] == "still" and r["hardwareAcceleration"] == "prefer-hardware":
                self.assertEqual(r["oracle"], "exact")
            if enabled:
                self.assertEqual(int(r["samples"]) == 0, r["case"] == "pq10")

        def key(r):
            return r["source"], r["path"]

        corpus = read("web-public")
        self.assertCountEqual(map(key, corpus), set(map(key, read("heic-public"))))
        plans = {key(r): r for r in corpus if r["status"] == "demuxed"}
        playback = read("web-playback")
        self.assertEqual(len(plans), 48)
        self.assertCountEqual(map(key, playback), plans.keys())
        self.assertEqual(Counter(r["oracle"] for r in playback),
                         {"exact": 39, "EncodingError": 8, "n/a": 1})
        for r in playback:
            plan = plans[key(r)]
            mono = plan["chroma"] == "400"
            self.assertEqual(r["status"], "supported")
            self.assertEqual(r["outcome"], "decode" if mono else "decoded")
            self.assertEqual(r["frames"], "0" if mono else plan["chunks"])
            self.assertEqual(r["oracle"], "EncodingError" if mono else
                             "n/a" if plan["category"] == "sequence" else "exact")

    def test_alternative_encoders_and_alpha(self):
        def records(name):
            with (ROOT / "docs" / ("alt-" + name + ".csv")).open() as f:
                return list(csv.DictReader(f))
        rows = records("interop")
        pairs = records("encoding")
        self.assertEqual(len(pairs), 61)
        def key(r):
            return r["plugin"], r["kind"], r["case"]

        self.assertEqual(len(set(map(key, pairs))), 61)
        self.assertEqual(sum(r["alpha_depth"] != "0" for r in rows), 44)
        self.assertEqual(sum(int(r["same_color"]) for r in pairs), 50)
        self.assertEqual(sum(int(r["same_payload"]) for r in pairs), 46)
        self.assertEqual(Counter((key(r), r["writer"]) for r in rows),
                         Counter((key(r), w) for r in pairs for w in ("rust", "libheif")))
        self.assertEqual({r["plugin"] for r in rows}, {"rav1e", "svt", "kvazaar"})
        self.assertEqual(sum(int(r["frames"]) for r in rows), 698)
        self.assertEqual(sum(int(r["seeks"]) for r in rows), 1280)
        for r in rows:
            self.assertEqual(r["readback"], "exact")
            self.assertGreater(int(r["file_bytes"]), int(r["payload_bytes"]))
            if r["kind"] == "movie" and r["writer"] == "rust":
                sync = ",".join(map(str, range(0, 5, int(r["keyint"]))))
                self.assertEqual(r["sync"], sync)
                self.assertEqual(r["alpha_sync"], "-" if r["alpha_depth"] == "0" else sync)
        lossless = records("lossless")
        self.assertEqual(len(lossless), 12)
        for r in lossless:
            self.assertEqual(r["result"], "exact" if r["plugin"] == "kvazaar" else
                             "rejected" if r["writer"] == "rust" else "lossy")
        self.assertEqual(len(records("parameters")), 17)
        self.assertEqual(sum(int(r["assertions"]) for r in records("upstream")), 510)

    def test_vvc_readback_timing_and_delay(self):
        def records(name):
            with (ROOT / "docs" / ("vvc-" + name + ".csv")).open() as f:
                return list(csv.DictReader(f))

        suites = records("upstream")
        self.assertEqual({r["suite"] for r in suites}, {
            "vvc_sps", "sequence_vvc_decoder_latency", "coded_picture_count", "sequence_mixed_frame_size"})
        self.assertTrue(all(int(r["assertions"]) >= int(r["executions"]) >= int(r["roots"]) > 0
                            for r in suites))
        delay = records("latency")
        self.assertEqual({(r["decoder"], r["requested_threads"]) for r in delay},
                         {("vvdec", "32"), ("vvdec", "1"), ("ffmpeg", "4"), ("ffmpeg", "1")})
        for row in delay:
            self.assertEqual((row["frames"], row["timing"], row["end"]), ("48", "same", "eof"))
            self.assertEqual((row["rgb_max_abs"], row["native_max_abs"]), ("0", "0"))
            self.assertEqual(int(row["rgb_bytes"]), 48 * 64 * 64 * 3)
            self.assertEqual(int(row["plane_bytes"]), 48 * 64 * 64 * 3 // 2)
        writes = records("encoding")
        self.assertEqual(Counter(r["encoder"] for r in writes), {"vvenc": 18, "uvg266": 8})
        for row in writes:
            if row["encoder"] == "uvg266" and row["kind"] == "movie":
                self.assertEqual((row["rust_sps_fps"], row["libheif_sps_fps"]), ("10/1", "1/10"))
            if row["libheif"] == "ok":
                self.assertEqual((row["same_packets"], row["same_slices"], row["cross_max_abs"]), ("1", "1", "0"))
                self.assertEqual(row["rust_psnr"], row["libheif_psnr"])
                self.assertEqual(int(row["rust_bytes"]) - int(row["libheif_bytes"]), int(row["delta_bytes"]))
            else:
                self.assertEqual((row["depth"], row["libheif"]), ("10", "unsupported-depth"))
        reads = records("interop")
        self.assertEqual(Counter(r["writer"] for r in reads), {"libheif": 34, "rust": 52})
        self.assertEqual(sum(int(r["frames"]) for r in reads), 480)
        self.assertEqual(sum(int(r["seeks"]) for r in reads), 880)
        for row in reads:
            self.assertEqual((row["libheif_max_abs"], row["ffmpeg_max_abs"], row["timing"]),
                             ("0", "0", "same"))
            self.assertEqual(int(row["seeks"]), 2 * int(row["frames"]) if row["kind"] == "movie" else 0)
        self.assertEqual(Counter(r["result"] for r in records("switch")), {"same": 6})
        self.assertEqual(Counter(r["libheif_max_abs"] for r in records("aperture")), {"0": 10})
        self.assertEqual(Counter(r["libheif"] for r in records("lengths")), {"same": 4, "rejected-length": 8})
        self.assertEqual(Counter(r["rust_status"] for r in records("reorder")),
                         {"same": 6, "rejected-edit": 2})
        for row in records("reorder"):
            rejected = row["writer"] == "libheif" and row["clock"] == "variable"
            self.assertEqual(row["rust_status"] == "rejected-edit", rejected)
            self.assertEqual(row["durations"] != row["libheif_durations"], rejected)
        self.assertEqual(Counter(r["status"] for r in records("lossless") if r["writer"] == "libheif"),
                         {"lossy": 2, "rejected": 2})
        self.assertEqual([r["status"] for r in records("lossless") if r["writer"] == "rust"],
                         ["unsupported", "unsupported"])

    def test_avc_reconstruction_and_track_timing(self):
        def records(name):
            with (ROOT / "docs" / ("avc-" + name + ".csv")).open() as f:
                return list(csv.DictReader(f))

        self.assertEqual(records("upstream"), [
            {"suite": "avc_box", "roots": "5", "executions": "8", "assertions": "38"}])
        writes = records("encoding")
        self.assertEqual(Counter(r["kind"] for r in writes), {"movie": 27, "still": 26})
        for r in writes:
            self.assertEqual((r["same_slices"], r["cross_max_abs"]), ("1", "0"))
            self.assertEqual(r["rust_psnr"], r["libheif_psnr"])
            if r["mode"] == "lossless":
                self.assertEqual(r["rust_psnr"], "inf")
        reads = records("interop")
        self.assertEqual(Counter(r["writer"] for r in reads), {"libheif": 62, "rust": 62})
        self.assertEqual(sum(int(r["seeks"]) for r in reads), 2480)
        for r in reads:
            self.assertEqual((r["libheif_max_abs"], r["ffmpeg_max_abs"], r["timing"]), ("0", "0", "same"))
            if r["libheif_layout"] != "same":
                self.assertEqual((r["chroma"], r["libheif_layout"]), ("400", "neutral-420"))
        reorder = records("reorder")
        self.assertEqual(Counter(r["rust_status"] for r in reorder),
                         {"same": 10, "rejected-order": 5, "rejected-pixels": 3})
        for r in reorder:
            if r["rust_status"] == "rejected-order":
                self.assertEqual((r["writer"], r["clock"]), ("libheif", "vfr"))
                self.assertNotEqual(r["durations"], r["libheif_durations"])
            else:
                self.assertEqual(r["durations"], r["libheif_durations"])
                if r["rust_status"] == "rejected-pixels":
                    self.assertEqual((r["decoder"], r["libheif_max_abs"]), ("openh264", "156"))
                else:
                    self.assertEqual((r["libheif_max_abs"], r["seeks"]), ("0", "40"))
        self.assertEqual(Counter(r["result"] for r in records("switch")), {"same": 5})
        self.assertEqual(Counter(r["libheif_max_abs"] for r in records("aperture")), {"0": 10})
        self.assertEqual(Counter(r["libheif"] for r in records("lengths")), {"same": 4, "rejected-length": 8})
        self.assertEqual([r["max_abs"] for r in records("lossless") if r["setting"] == "lossless"], ["0"] * 4)

    def test_jpeg2000_reconstruction_and_reference_scope(self):
        def records(name):
            with (ROOT / "docs" / ("j2k-" + name + ".csv")).open() as f:
                return list(csv.DictReader(f))

        suites = records("upstream")
        self.assertEqual(len(suites), 5)
        self.assertEqual(sum(int(r["cases"]) for r in suites), 58)
        self.assertEqual(sum(int(r["assertions"]) for r in suites), 432)
        encodes = records("encoding")
        self.assertEqual(Counter(r["kind"] for r in encodes), {"still": 96, "single": 24, "movie": 24})
        for r in encodes:
            self.assertEqual(r["same_packets"], "1")
            self.assertEqual(r["libheif_packet_bytes"], r["rust_packet_bytes"])
            self.assertFalse(r["codec"] == "ht" and r["kind"] == "movie")
        reads = records("interop")
        self.assertEqual(Counter((r["rust_status"], r["libheif_mode"]) for r in reads),
                         {("ok", "direct"): 552, ("ok", "separate-frames"): 16,
                          ("rejected-divergent", "direct"): 48,
                          ("rejected-divergent", "separate-frames"): 8})
        self.assertEqual(sum(int(r["seeks"]) for r in reads), 1792)
        for r in reads:
            if r["libheif_mode"] == "separate-frames":
                self.assertEqual((r["kind"], r["codec"], r["decoder"]), ("movie", "ht", "ffmpeg"))
            if r["rust_status"] == "ok":
                self.assertEqual(r["libheif_max_abs"], "0")
                self.assertLessEqual(int(r["openjpeg_max_abs"]), 1)
                if r["mode"] == "lossless":
                    self.assertEqual(r["source_max_abs"], "0")
            else:
                self.assertEqual((r["codec"], r["decoder"], r["mode"]), ("ht", "ffmpeg", "lossless"))
                self.assertGreater(int(r["ref_source_max_abs"]), 0)
                self.assertEqual((r["frames"], r["seeks"], r["source_max_abs"]), ("0", "0", ""))
        levels = records("levels")
        self.assertEqual(Counter(int(r["levels"]) for r in levels), {n: 24 for n in range(6)})
        for r in levels:
            if r["levels"] == "0":
                self.assertEqual(r["rust_encode"], "rejected-zero")
                self.assertGreater(int(r["ref_openjpeg_max_abs"]), 0)
            else:
                self.assertEqual(r["ref_openjpeg_max_abs"], "0")
                self.assertEqual(r["rust_ffmpeg"] == "ok", r["ref_ffmpeg_max_abs"] == "0")

    def test_uncompressed_native_contract(self):
        def read(name):
            with (ROOT / "docs" / ("uncompressed-" + name + ".csv")).open() as f:
                return list(csv.DictReader(f))

        upstream = read("upstream")
        self.assertEqual(len({r["suite"] for r in upstream}), 32)
        self.assertEqual(len({(r["suite"], r["case"]) for r in upstream}), 181)
        self.assertEqual({r["libheif_1_23_7"] for r in upstream}, {"passed"})
        rows = read("interop")
        self.assertEqual(Counter(r["kind"] for r in rows), {"unci": 166, "uncv": 16})
        self.assertEqual(Counter(r["source"] for r in rows),
                         {"upstream-data": 85, "upstream-encode": 26, "upstream-components": 17,
                          "libheif": 4, "rust": 50})
        self.assertEqual(len({r["file"] for r in rows}), len(rows))
        self.assertEqual(sum(int(r["pictures"]) for r in rows), 252)
        self.assertEqual(sum(int(r["rust_seeks"]) for r in rows), 148)
        for r in rows:
            self.assertEqual(r["native"], "exact")
            self.assertEqual(r["repacked"], "exact" if r["kind"] == "unci" else "")
            self.assertRegex(r["frames_sha256"], r"^[0-9a-f]{64}$")
            if r["source"] == "upstream-data":
                self.assertRegex(r["source_sha256"], r"^[0-9a-f]{64}$")
            self.assertGreater(int(r["plane_bytes"]), 0)
        hashes = {r["file"]: r["frames_sha256"] for r in rows}
        for fmt in ("rgb", "rgba"):
            self.assertEqual(hashes["still-" + fmt], hashes["still-short-" + fmt])
        for codec in ("brotli", "zlib", "deflate"):
            for unit in ("image", "tiles", "rows", "tiled-rows"):
                self.assertEqual(hashes["compressed-" + codec + "-" + unit], hashes["still-rgb"])
        suites = read("suites")
        names = {r["suite"] for r in upstream} | {"component_descriptions", "pixel_data_types"}
        self.assertEqual(len(suites), 34)
        self.assertEqual({r["suite"] for r in suites}, names)
        self.assertEqual({r["libheif_1_23_7"] for r in suites}, {"passed"})
        for field, count in (("catch_records", 193), ("assertions", 119513), ("reader_calls", 292),
                             ("unique_inputs", 65), ("rgb_outputs", 5)):
            self.assertEqual(sum(int(r[field]) for r in suites), count)
        for r in suites:
            for count, digest in (("reader_calls", "inputs_sha256"), ("rgb_outputs", "rgb_sha256")):
                self.assertRegex(r[digest], r"^[0-9a-f]{64}$" if int(r[count]) else r"^$")
        inputs = read("inputs")
        self.assertEqual(len(inputs), 26)
        self.assertEqual({r["file"] for r in inputs}, {r["file"] for r in rows if r["source"] == "upstream-encode"})
        changed = {f"encode_rrggbb_{depth}_be.heif" for depth in (9, 10, 12, 13)}
        for r in inputs:
            self.assertEqual(r["libheif_output_sha256"], hashes[r["file"]])
            self.assertEqual(r["input_sha256"] != r["libheif_output_sha256"], r["file"] in changed)
            self.assertEqual(r["libheif_encode_vs_input"], "different" if r["file"] in changed else "exact")
            self.assertEqual((r["rust_encode_vs_input"], r["libheif_reads_rust"]), ("exact", "exact"))
        for table, count in (("test-targets", 34), ("test-cases", 147), ("test-details", 62)):
            covered = [r for r in self.ports[table] if (r.name if table == "test-targets" else r.group) in names]
            self.assertEqual(len(covered), count)
            for r in covered:
                self.assertEqual((r.implementation, r.verification), ("已移植", "已验证"))
                self.assertIn("docs/uncompressed-suites.csv", r.evidence.split())

    def test_jpeg_interop_and_output_limits(self):
        def read(name):
            with (ROOT / "docs" / ("jpeg-" + name + ".csv")).open() as f:
                return list(csv.DictReader(f))

        rows = read("interop")
        self.assertEqual(len(rows), 68)
        self.assertEqual(sum(int(r["pictures"]) for r in rows), 552)
        self.assertEqual(sum(int(r["rust_seeks"]) for r in rows), 1040)
        self.assertEqual(len({r["input"] for r in rows if r["writer"] == "libheif"}), 5)
        self.assertEqual(len({r["input"] for r in rows if r["writer"] == "rust"}), 20)
        keys = {(r["input"], r["decoder"], r["requested_threads"]):r for r in rows}
        self.assertEqual(len(keys), len(rows))
        for (name, backend, threads), row in keys.items():
            self.assertEqual(row["result"], "same")
            self.assertEqual(len(row["frames_sha256"]), 64)
            if name.startswith("movie-"):
                self.assertEqual(row["frames_sha256"], keys[name, backend, "1"]["frames_sha256"])
            if name == "movie-reorder":
                normal = keys["movie-switch", backend, threads]
                self.assertEqual((row["pictures"], row["ticks"]), ("44", "1760"))
                self.assertEqual(row["frames_sha256"], normal["frames_sha256"])
        self.assertEqual({(r["fixture"], r["hevc"], r["jpeg"], r["rust_pushes"], r["libheif_pushes"], r["stop"])
                          for r in read("budget")},
                         {("mock-jpeg", "0", "1", "1", "1", "limit"),
                          ("mock-switch", "10", "1", "11", "11", "limit")})
        encoding = read("encoding")
        self.assertEqual([(int(r["quality"]), int(r["samples"])) for r in encoding],
                         [(0, 1), (50, 1), (90, 1), (100, 1), (90, 3)])
        for row in encoding:
            self.assertEqual(row["result"], "same")
            self.assertEqual(int(row["rust_bytes"]) - int(row["libheif_bytes"]),
                             27 if row["samples"] == "3" else 0)
        hidden = read("hidden")
        self.assertEqual({(r["decoder"], r["requested_threads"]) for r in hidden},
                         set(product(("auto", "ffmpeg"), ("1", "4"))))
        for row in hidden:
            self.assertEqual(row["result"], "libheif-displays-hidden")
            self.assertEqual((row["libheif_frames"], row["rust_frames"], row["rust_seeks"]),
                             ("44", "40", "80"))
            self.assertEqual(row["libheif_sha256"],
                             keys["movie-switch", row["decoder"], row["requested_threads"]]["frames_sha256"])
        cases = {r.origin:r for r in self.ports["test-cases"]}
        for name, lines in (("sequence_no_decoder_output", [321, 345]), ("jpeg_coded_size", [53, 64])):
            for line in lines:
                case = cases[f"tests/{name}.cc#L{line}"]
                self.assertEqual((case.implementation, case.verification), ("已移植", "已验证"))
                self.assertIn("docs/jpeg.zh-CN.md", case.evidence.split())

    def test_decoder_backends(self):
        def read(name):
            with (ROOT / "docs" / ("decoder-" + name + ".csv")).open() as f:
                return list(csv.DictReader(f))

        plugins = {("avif", "aom"), ("avif", "ffmpeg"), ("heic", "ffmpeg")}
        rows = read("interop")
        layouts = {("still", bits, "", "") for bits in ("8", "10", "12")}
        layouts.update((case, "8", plays, raw) for case, plays, raw in
                       product(("short", "inter", "same", "switch"), "12", "01"))
        self.assertEqual(len(rows), 114)
        self.assertEqual(sum(int(r["frames"]) for r in rows), 318)
        self.assertEqual({((r["format"], r["backend"]), r["threads"],
                           (r["case"], r["bits"], r["plays"], r["ignore_edits"])) for r in rows},
                         set(product(plugins, "14", layouts)))
        for r in rows:
            self.assertEqual(r["native_and_time"], "same")
            self.assertRegex(r["sha256"], "^[0-9a-f]{64}$")
            self.assertTrue(r["version"] and r["implementation"])
            if r["case"] != "still":
                times = ["100"] if r["case"] == "short" else ["100", "250", "400"]
                times *= 1 if r["ignore_edits"] == "1" else int(r["plays"])
                self.assertEqual(r["durations"].split(), times)
                self.assertEqual(int(r["frames"]), len(times))
        tracks = read("tracks")
        self.assertEqual(len(tracks), 46)
        self.assertEqual(sum(int(r["frames"]) for r in tracks), 1364)
        self.assertEqual(Counter(r["end"] for r in tracks), {"eof": 42, "rejected": 4})
        for r in tracks:
            self.assertEqual(r["pixels_and_time"], "same")
            if r["end"] == "rejected":
                self.assertTrue(r["path"].endswith("animated_alpha_sample_without_shown_frame.avif"))
                self.assertEqual(r["frames"], "1")

        def key(r):
            return r["format"], r["backend"], r["repository"], r["path"]

        public = read("public")
        self.assertEqual(len(public), 608)
        self.assertEqual(len({key(r) for r in public}), 608)
        self.assertEqual(Counter((r["format"], r["backend"]) for r in public),
                         {("avif", "aom"): 251, ("avif", "ffmpeg"): 251, ("heic", "ffmpeg"): 106})
        self.assertEqual(Counter(r["result"] for r in public),
                         {"same": 503, "both-rejected": 82, "default-only": 23})
        probes = read("differences")
        self.assertEqual({key(r) for r in probes}, {key(r) for r in public if r["result"] == "default-only"})
        self.assertEqual(Counter(r["libheif"] for r in probes), {"decoded": 20, "rejected": 3})


    def test_sequence_writers_and_interop(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("序列编码", "原始样本", "轨道和时基", "轨道引用", "逐帧解码"):
            row = features[name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            for path in ("docs/sequence-encode.csv", "docs/sequence-reencode.csv",
                         "crates/heif-core/src/sequence/write.rs", "crates/native/sequence_encode.rs",
                         "benchmarks/sequence/interop.py", "benchmarks/sequence/public.py"):
                self.assertIn(path, row.evidence.split())
        api = {r.name: r for r in self.tables["api"]}
        for name in ("heif_context_add_visual_sequence_track", "heif_image_set_duration",
                     "heif_track_encode_sequence_image", "heif_track_encode_end_of_sequence"):
            self.assertEqual((api[name].implementation, api[name].verification), ("已实现", "已验证"))
            self.assertIn("docs/c-sequences.csv", api[name].evidence.split())
            self.assertIn("docs/sequence-encode.csv", api[name].evidence.split())
        options = {r.name: r for r in self.tables["config"] if r.group == "heif_sequence_encoding_options"}
        self.assertEqual(len(options), 8)
        for key, row in options.items():
            self.assertIn("docs/sequence-options.zh-CN.md", row.evidence.split())
            if key in ("version", "save_alpha_channel"):
                self.assertEqual((row.implementation, row.verification), ("已实现", "已验证"))
            else:
                self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
        for case in self.tables["test-cases"]:
            if case.group == "sequence_null_options":
                self.assertEqual((case.implementation, case.verification), ("已移植", "已验证"))
        with (ROOT / "docs/sequence-encode.csv").open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 96)
        variants = {("1", "1", "lossless"), ("3", "2", "lossless"),
                    ("4", "infinite", "lossless"), ("3", "1", "75")}
        self.assertEqual({(r["codec"], r["writer"], r["depth"], r["alpha"],
                           (r["keyint"], r["plays"], r["quality"])) for r in rows},
                         set(product(("heic", "avif"), ("rust", "reference"),
                                     ("8", "10", "12"), ("0", "1"), variants)))
        for r in rows:
            self.assertEqual({r["writer"], r["reader"]}, {"rust", "reference"})
            self.assertEqual((r["timing"], r["plane_bytes"], r["threads"]), ("exact", "exact", "1 4"))
            self.assertEqual((r["frames"], r["media_ticks"], r["rust_seeks"]), ("9", "334", "36"))
            self.assertEqual(r["lossless_source"], "exact" if r["quality"] == "lossless" else "n/a")
            self.assertEqual(r["replayed_frames"], "0" if r["plays"] == "1" else "18")
        with (ROOT / "docs/sequence-reencode.csv").open() as f:
            corpus = list(csv.DictReader(f))
        self.assertEqual([(r["frames"], r["bits"], r["alpha"]) for r in corpus],
                         [("24", "8", "n/a"), ("95", "10", "n/a"), ("48", "8", "exact")])
        for r in corpus:
            self.assertEqual((r["yuv"], r["timing"], r["threads"]), ("exact", "exact", "1 4"))
            self.assertEqual(int(r["rust_seeks"]), 4 * int(r["frames"]))

    def test_sequence_composition_and_independent_primary(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("HEIC B 帧写入", "动画独立封面", "序列编码", "原始样本", "轨道和时基"):
            row = features[name]
            expected = ("已实现", "差异复现") if name == "HEIC B 帧写入" else ("部分实现", "局部验证")
            if name == "动画独立封面":
                expected = ("已实现", "已验证")
            self.assertEqual((row.implementation, row.verification), expected)
            for path in ("docs/sequence-composition.csv", "docs/sequence-public-cover.csv",
                         "benchmarks/sequence/composition.py", "crates/heif-core/src/pair.rs"):
                self.assertIn(path, row.evidence.split())
        gop = next(r for r in self.tables["config"] if r.name == "gop_structure")
        self.assertIn("with_b_frames", gop.gap)
        with (ROOT / "docs/sequence-composition.csv").open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 96)
        variants = {("heic", "0", "1"), ("heic", "0", "3"), ("avif", "0", "1"),
                    ("avif", "0", "3"), ("heic", "1", "6"), ("heic", "2", "12"),
                    ("heic", "3", "12")}
        self.assertEqual({(r["codec"], r["max_b"], r["interval"]) for r in rows}, variants)
        self.assertEqual(sum(r["cover"] == "exact" for r in rows), 84)
        self.assertEqual(sum(r["ffmpeg"] == "exact" for r in rows), 42)
        self.assertEqual(sum(int(r["b_pictures"] or 0) for r in rows), 198)
        self.assertEqual(sum(int(r["rust_seeks"]) for r in rows), 3240)
        for r in rows:
            if r["cover_bits"]:
                self.assertNotEqual(r["cover_bits"], r["depth"])
                self.assertEqual(r["cover"], "exact")
            if r["max_b"] != "0":
                offsets = list(map(int, r["ctts_v1"].split()))
                self.assertLess(min(offsets), 0)
                self.assertGreater(max(offsets), 0)
                times, dts = [], 0
                for duration, offset in zip(map(int, r["stts"].split()), offsets, strict=True):
                    times.append(dts + offset)
                    dts += duration
                if r["clock"] == "vfr" and r["writer"] == "reference":
                    self.assertEqual(times.count(122), 2)
                    self.assertEqual((r["rust"], r["reference"]), ("duplicate-cts", "wrong-duration"))
                    continue
                self.assertEqual(len(set(times)), 9)
                self.assertEqual(r["ffmpeg"], "exact")
            self.assertEqual((r["rust"], r["reference"]), ("exact", "exact"))
        with (ROOT / "docs/sequence-public-cover.csv").open() as f:
            public = list(csv.DictReader(f))
        self.assertEqual([int(r["frames"]) for r in public], [24, 95, 48])
        for r in public:
            self.assertEqual((r["yuv"], r["timing"], r["cover"]), ("exact",) * 3)
            self.assertEqual(int(r["reordered_samples"]) > 0, r["codec"] == "heic")

    def test_open_gop_and_unsigned_offsets(self):
        for feature in self.tables["features"]:
            if feature.name in ("HEIC B 帧写入", "轨道和时基", "原始样本", "轨道引用", "逐帧解码", "序列编码"):
                for path in ("docs/sequence-open-gop.csv", "benchmarks/sequence/open_gop.py",
                             "benchmarks/sequence/build_diagnostic.py"):
                    self.assertIn(path, feature.evidence.split())
        gop = next(r for r in self.tables["config"] if r.name == "gop_structure")
        self.assertIn("with_gop", gop.gap)
        with (ROOT / "docs/sequence-open-gop.csv").open() as f:
            rows = list(csv.DictReader(f))
        keys = {(r["source"], r["writer"], r["depth"], r["alpha"], r["open_gop"],
                 r["b_pyramid"], r["ctts"]) for r in rows}
        self.assertEqual((len(rows), len(keys)), (80, 80))
        self.assertEqual(sum(int(r["frames"]) for r in rows), 1416)
        self.assertEqual(sum(int(r["rust_seeks"]) for r in rows), 5664)
        self.assertEqual(sum(int(r["libheif_frames"]) for r in rows), 1356)
        self.assertEqual(sum(int(r["duration_mismatches"]) for r in rows), 72)
        self.assertEqual(sum(int(r["alpha_mismatches"]) for r in rows), 24)
        self.assertEqual(sum(r["ctts"] == "0" for r in rows), 28)
        self.assertEqual(sum(r["writer"] == "reference" for r in rows), 24)
        for r in rows:
            public = r["source"] == "image-sequence.heics"
            self.assertEqual(int(r["frames"]), 24 if public else 17)
            self.assertEqual((r["rust"], r["ffmpeg"], r["cover"]), ("exact",) * 3)
            self.assertEqual(int(r["shift"]) > 0, r["ctts"] == "0")
            if r["alpha"] == "1":
                self.assertEqual(int(r["alpha_shift"]) > 0, r["ctts"] == "0")
            self.assertEqual(int(r["cra"]) > 0, r["open_gop"] == "1")
            self.assertEqual(int(r["rasl"]) > 0, r["open_gop"] == "1")
            self.assertEqual(int(r["reference_b"]) > 0, r["b_pyramid"] == "1")
            self.assertLess(int(r["reference_b"]), int(r["b_pictures"]))
            self.assertEqual(r["libheif_repetitions"], r["ctts"])
            missing = r["missing_indices"].split()
            self.assertEqual(int(r["libheif_frames"]) + len(missing), int(r["frames"]))
            self.assertEqual(r["libheif"], "short" if missing else "exact")
            self.assertEqual(bool(missing), r["b_pyramid"] == "1")
            if not missing:
                self.assertEqual((r["alpha_mismatches"], r["duration_mismatches"]), ("0", "0"))

    def test_dynamic_descriptions_and_reverse_edits(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("轨道和时基", "原始样本", "逐帧解码", "序列编码", "轨道引用"):
            for path in ("docs/sequence-dynamic.csv", "docs/sequence-dynamic-public.csv",
                         "benchmarks/sequence/dynamic.py", "benchmarks/sequence/dynamic_public.py",
                         "crates/heif-sequence/src/lib.rs", "crates/heif-core/src/sequence/mixed.rs"):
                self.assertIn(path, features[name].evidence.split())
        with (ROOT / "docs/sequence-dynamic.csv").open() as f:
            rows = list(csv.DictReader(f))
        keys = {(r["first"], r["bits"], r["layout"], r["mode"]) for r in rows}
        self.assertEqual((len(keys), len(rows)), (126, 126))
        for k, n in (("frames", 1326), ("mixed_seeks", 7956), ("native_seeks", 2328),
                     ("ffmpeg_packets", 918)):
            self.assertEqual(sum(int(r[k]) for r in rows), n)
        for r in rows:
            mixed = r["first"] != r["middle"]
            self.assertEqual(mixed, r["layout"] in ("codec", "both"))
            plain = r["mode"] == "normal"
            self.assertEqual((r["rust"], r["libheif_packets"]), ("exact", "exact"))
            self.assertEqual(int(r["frames"]), 17 if r["mode"] == "split" else 9)
            self.assertEqual(int(r["mixed_seeks"]), int(r["frames"]) * 6)
            self.assertEqual(int(r["native_seeks"]), 0 if mixed else int(r["frames"]) * 4)
            self.assertEqual(r["libheif_frames"], "9")
            self.assertEqual(r["libheif_pixels"] == r["libheif_duration"] == "exact", plain)
            self.assertEqual(int(r["ffmpeg_packets"]), 6 if mixed else 9)
            self.assertEqual(r["ffmpeg_warning"], "multiple-fourcc" if mixed else "")
            self.assertEqual(r["ffmpeg_pixels"] == r["ffmpeg_pts"] == r["ffmpeg_duration"] == "exact",
                             plain and not mixed)
        with (ROOT / "docs/sequence-dynamic-public.csv").open() as f:
            public = list(csv.DictReader(f))
        self.assertEqual(len(public), 19)
        self.assertEqual(sum(int(r["frames"]) for r in public), 864)
        self.assertEqual(sum(int(r["seeks"]) for r in public), 108)
        for r in public:
            self.assertEqual((r["native_planes"], r["timing"]), ("exact", "exact"))
            missing = r["path"].endswith("/animated_alpha_sample_without_shown_frame.avif")
            self.assertEqual(r["end"], "missing-alpha" if missing else "eof")

    def test_sequence_track_selection_and_metadata(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("轨道和时基", "原始样本", "逐帧解码", "序列编码", "轨道引用", "元数据轨道"):
            evidence = features[name].evidence.split()
            for item in ("docs/sequence-tracks.csv", "benchmarks/sequence/tracks.py",
                         "crates/heif-core/src/sequence/movie.rs", "crates/heif-core/src/sequence/write/mux.rs"):
                self.assertIn(item, evidence)
        self.assertIn("SequenceMuxer::add_uri_track", features["元数据轨道"].gap)
        self.assertIn("SequenceMovie::referring_tracks", features["轨道引用"].gap)
        with (ROOT / "docs/sequence-tracks.csv").open() as f:
            rows = list(csv.DictReader(f))
        keys = {(r["codec"], r["writer"], r["bits"], r["handlers"]) for r in rows}
        self.assertEqual((len(keys), len(rows)), (54, 54))
        for k, n in (("tracks", 132), ("references", 120), ("frames", 504),
                     ("uri_samples", 144), ("rust_seeks", 2016)):
            self.assertEqual(sum(int(r[k]) for r in rows), n)
        self.assertEqual(sum(r["writer"] == "ffmpeg" for r in rows), 6)
        for r in rows:
            self.assertEqual(r["libheif_repetitions"], "0" if r["writer"] == "ffmpeg" else "1")
            self.assertEqual(r["rust_plays"], "1")
            for key in ("libheif_rust_directory", "all_packets_and_timing", "all_native_yuv"):
                self.assertEqual(r[key], "exact")

    def test_remux_packet_and_visible_frame_results(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("轨道和时基", "原始样本", "逐帧解码", "序列编码"):
            self.assertIn("P10.23", features[name].gap)
            for path in ("docs/sequence-remux.csv", "docs/sequence-remux.zh-CN.md",
                         "benchmarks/sequence/remux.py", "benchmarks/sequence/remux.rs"):
                self.assertIn(path, features[name].evidence.split())
        with (ROOT / "docs/sequence-remux.csv").open() as file:
            rows = list(csv.DictReader(file))
        counts = {("avif", "split"): (2, 0), ("avif", "resize"): (18, 0),
                  ("heic", "resize"): (18, 0), ("heic", "future"): (5, 1),
                  ("heic", "holes"): (3, 3), ("heic", "resize-hidden"): (15, 3),
                  ("heic", "C041"): (8, 1)}
        keys = {(c, case, h, m) for c, case in counts for h in ("pict", "vide")
                for m in ("copy", "lossless") if m == "copy" or case not in ("C041", "split")}
        self.assertEqual(len(rows), len(keys))
        for r in rows:
            codec, case, handler, method = [r[k] for k in ("codec", "case", "handler", "method")]
            keys.remove((codec, case, handler, method))
            visible, hidden = counts[codec, case]
            if method == "lossless":
                hidden = 0
            self.assertEqual((int(r["packets"]), int(r["frames"]), int(r["non_output"])),
                             (visible+hidden, visible, hidden))
            self.assertEqual(int(r["switches"]), 2 if case.startswith("resize") else 0)
            self.assertEqual(int(r["edits"]), int(case == "C041"))
            for k in ("rust_visible", "libheif_packets", "ffprobe_packets"):
                self.assertEqual(r[k], "exact")
            self.assertEqual(r["libheif_pixels"], "extra" if hidden else "exact")
            self.assertEqual(int(r["libheif_frames"]), visible + hidden)
            if not hidden or case == "C041":
                for k in ("ffmpeg_pixels", "ffmpeg_pts", "ffmpeg_duration"):
                    self.assertEqual(r[k], "exact")
            else:
                self.assertEqual(r["ffmpeg_pixels"], "dts-error" if case == "future" else "extra")
            if handler == "pict":
                self.assertEqual((r["gst_frames"], r["gst_pixels"]), ("0", "no-stream"))
            else:
                self.assertEqual(int(r["gst_frames"]), visible)
                self.assertEqual(r["gst_pixels"], "different" if hidden and case != "C041" else "exact")
                self.assertEqual(r["gst_duration"], "different" if hidden else "exact")
                if not hidden:
                    self.assertEqual(r["gst_pts"], "exact")
        self.assertFalse(keys)

    def test_audio_edits_and_sample_windows(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("轨道和时基", "原始样本", "逐帧解码", "序列编码"):
            self.assertIn("P10.22", features[name].gap)
            for item in ("docs/sequence-audio.csv", "docs/sequence-vfr.csv",
                         "benchmarks/sequence/audio.py", "benchmarks/sequence/audio.rs"):
                self.assertIn(item, features[name].evidence.split())
        with (ROOT / "docs/sequence-audio.csv").open() as f:
            rows = list(csv.DictReader(f))
        # Physical start, audible length, FFmpeg default samples, playbin samples.
        cases = {
            "primed": (1024, 12288, 12288, 11264), "tail": (1024, 12000, 12288, 11264),
            "clip": (3072, 8016, 8192, 7168), "inside": (1357, 8016, 8883, 7859),
            "delay": (1024, 8016, 8192, 7168), "gap": (1024, 7056, 7168, 6144),
            "splice": (1024, 8016, 8192, 6144), "rounded": (1024, 9854, 10240, 9217),
            "fraction": (1024, 12288, 12288, 11264), "multi": (1024, 12288, 12288, 11264),
            "channels": (1024, 12288, 12288, 9216),
        }
        self.assertEqual(len(rows), 44)
        self.assertEqual({(r["case"], r["codec"], r["handler"]) for r in rows},
                         set(product(cases, ("avif", "heic"), ("vide", "pict"))))
        self.assertEqual(sum(int(r["packets"]) for r in rows), 564)
        for r in rows:
            name = r["case"]
            video = r["handler"] == "vide"
            self.assertEqual(tuple(int(r[k]) for k in ("start", "audible_ticks", "ffmpeg_samples",
                                                        "gst_samples")), cases[name])
            self.assertEqual(r["gaps"], "960" if name == "gap" else "0")
            self.assertEqual(r["gst_start"], r["gaps"])
            self.assertEqual(r["frames"], "8")
            self.assertEqual(r["sample_rate"], "44100" if name == "rounded" else "48000")
            self.assertEqual(r["movie_scale"], {"fraction": "240000", "rounded": "441000"}.get(name, "48000"))
            self.assertEqual((r["descriptions"], r["switches"]),
                             ("2", "2") if name in ("multi", "channels") else ("1", "0"))
            for k in ("packet_copy", "rust_windows", "rust_planes", "libheif_color",
                      "ffmpeg_color", "ffmpeg_alpha"):
                self.assertEqual(r[k], "exact")
            self.assertEqual(r["libheif_audio"], "not-listed")
            self.assertEqual(r["libheif_alpha"], "missing" if video else "exact")
            self.assertEqual(r["ffmpeg_pcm"], "exact" if r["audible_ticks"] == r["ffmpeg_samples"] else "tail")
            self.assertEqual(r["gst_pcm"], "same")
            self.assertEqual(r["gst_video"], ("exact" if name == "fraction" else "duration")
                             if video else "no-video")

    def test_variable_frame_rate_previews(self):
        with (ROOT / "docs/sequence-vfr.csv").open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 6)
        self.assertEqual({(r["codec"], r["case"]) for r in rows},
                         set(product(("avif", "heic"), ("fraction", "inside", "multi"))))
        for r in rows:
            frac = r["case"] == "fraction"
            self.assertEqual((r["frames"], r["duration"]), ("8", "1001/3750" if frac else "167/1000"))
            self.assertEqual((r["ffmpeg_mov"], r["apng_delays"]), ("exact", "exact"))
            self.assertEqual(r["gst_mov"], "exact" if frac else "duration")
            self.assertEqual(r["ffmpeg_apng"], "timing" if frac else "exact")
        with (ROOT / "docs/sequence-vfr-rgb.csv").open() as f:
            rgb = list(csv.DictReader(f))
        self.assertEqual(len(rgb), 12)
        self.assertEqual({(r["output"], r["threads"], r["frame"]) for r in rgb},
                         set(product(("native", "rgb8"), ("1", "4"), ("0", "1", "2"))))
        for r in rgb:
            i = int(r["frame"])
            self.assertEqual(r["scale"], "90000")
            self.assertEqual(int(r["pts"]), (0, 100, 350)[i])
            self.assertEqual(int(r["rust_ticks"]), (100, 250, 400)[i])
            self.assertEqual(r["rust_ticks"], r["libheif_ticks"])

    def test_joint_player_exports(self):
        for r in self.tables["features"]:
            if r.name in ("轨道和时基", "逐帧解码", "序列编码", "原始样本", "轨道引用"):
                self.assertIn("P10.21", r.gap)
                for item in ("docs/sequence-joint.csv", "docs/sequence-preview.csv",
                             "docs/sequence-preview-public.csv", "benchmarks/sequence/joint.py",
                             "crates/heif-core/src/sequence/write/audio.rs",
                             "crates/heif-sequence/src/playback.rs"):
                    self.assertIn(item, r.evidence.split())
        with (ROOT / "docs/sequence-joint.csv").open() as f:
            rows = list(csv.DictReader(f))
        common = {"alpha", "prem", "depth", "joint"}
        b_cases = {"b", "v0", "vfr", "loop", "cut"}
        cases = {"avif": common | {"audio", "official-depth", "reorder"},
                 "heic": common | b_cases}
        self.assertEqual({(r["codec"], r["case"], r["handler"]) for r in rows},
                         {(c, s, h) for c in cases for s in cases[c] for h in ("vide", "pict")})
        self.assertEqual(len(rows), 32)
        self.assertEqual([sum(int(r[k]) for r in rows) for k in
                          ("frames", "extra", "alpha", "depth", "calibration", "audio_packets")],
                         [278, 12, 24, 22, 20, 128])
        for r in rows:
            name = r["case"]
            av = r["codec"] == "avif"
            video = r["handler"] == "vide"
            audio = name in {"audio", "joint", "reorder", "b", "v0", "vfr", "loop"}
            alpha = name not in {"depth", "official-depth", "audio"}
            depth = name not in {"alpha", "prem", "audio"}
            self.assertEqual((int(r["alpha"]), int(r["depth"]), int(r["calibration"])),
                             (alpha, depth, depth and name != "official-depth"))
            self.assertEqual((int(r["extra"]), int(r["edits"])), (6, 2) if name == "cut" else (0, 0))
            self.assertEqual(r["reordered"], "1+2+3" if name in b_cases else "-")
            for key in ("packet_copy", "rust_planes", "rust_rgba"):
                self.assertEqual(r[key], "exact")
            self.assertEqual(int(r["audio_packets"]), 8 if audio else 0)
            for key in ("ffmpeg_audio", "gst_audio"):
                self.assertEqual(r[key], "exact" if audio else "-")
            self.assertEqual(r["libheif_audio"], "not-listed" if audio else "-")
            ref = "incomplete" if name in b_cases else "exact"
            self.assertEqual(r["libheif_color"], ref)
            self.assertEqual(r["libheif_alpha"], ("missing" if video else ref) if alpha else "-")
            self.assertEqual(r["libheif_depth"], ref if depth else "-")
            timed = "timing" if name in ("vfr", "cut") else "exact"
            self.assertEqual(r["ffmpeg_color"], timed)
            self.assertEqual(r["ffmpeg_alpha"], timed if alpha else "-")
            self.assertEqual(r["ffmpeg_depth"], timed if depth else "-")
            self.assertEqual(r["ffmpeg_default_alpha"], "opaque" if alpha else "exact")
            if video:
                self.assertEqual(r["gst_video"], "count" if name == "cut" else timed)
            else:
                self.assertIn(r["gst_video"], ("no-video", "no-stream", "urim-only"))
            self.assertEqual(r["chromium_canvas"], "exact" if av else "unsupported")

    def test_player_single_stream_alpha(self):
        with (ROOT / "docs/sequence-preview.csv").open() as f:
            generated = list(csv.DictReader(f))
        with (ROOT / "docs/sequence-preview-public.csv").open() as f:
            public = list(csv.DictReader(f))
        self.assertEqual((len(generated), sum(int(r["frames"]) for r in generated)), (10, 88))
        self.assertEqual({(r["codec"], r["case"]) for r in generated},
                         set(product(("avif", "heic"), ("alpha", "prem", "depth", "joint")))
                         | {("avif", "reorder"), ("heic", "b")})
        self.assertEqual(sorted((r["case"], int(r["frames"])) for r in public),
                         [("alpha_video.avif", 48), ("anim.heic", 17)])
        for r in generated + public:
            self.assertEqual(r["premultiplied"], "1" if r["case"] == "prem" else "0")
            self.assertEqual(r["alpha"], "0" if r["case"] == "depth" else "1")
            for key in ("ffmpeg_mov", "gst_mov", "chromium_apng"):
                self.assertEqual(r[key], "exact")
            self.assertEqual(r["ffmpeg_apng"], "hidden-rgb" if r["case"] == "alpha_video.avif" else "exact")

    def test_player_exports(self):
        path = "docs/sequence-export.csv"
        for table, names in (
            ("features", ("轨道和时基", "序列编码", "轨道引用", "逐帧解码", "原始样本")),
            ("api", ("heif_track_get_number_of_repetitions", "heif_track_add_raw_sequence_sample",
                     "heif_track_encode_sequence_image", "heif_track_has_alpha_channel")),
        ):
            evidence = {r.name: r.evidence.split() for r in self.tables[table]}
            for name in names:
                self.assertIn(path, evidence[name])
        with (ROOT / path).open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual((len(rows), len({r["source"] for r in rows})), (58, 7))
        self.assertEqual(sum(int(r["frames"]) for r in rows), 574)
        independent = [r for r in rows if r["edits"] == "0"]
        self.assertEqual((len(independent), sum(int(r["frames"]) for r in independent)), (30, 358))
        self.assertEqual(sum(r["case"].startswith("lossless-") for r in rows), 8)
        cases = {(r["source"], r["case"], r["handler"]): r for r in rows}
        self.assertEqual(len(cases), len(rows))
        for r in rows:
            self.assertEqual(r["rust"], "exact")
            self.assertEqual(r["playbin"], "exact" if r["handler"] == "vide" else "no-stream")
            self.assertGreater(int(r["output_bytes"]), int(r["media_bytes"]))
            if r["source"].endswith(".heic"):
                self.assertEqual(r["chromium_canvas"], "unsupported")
            if r["case"] in ("false-sync", "unshared", "restart"):
                self.assertEqual(int(r["preroll"]),
                                 {"false-sync": 6, "unshared": 12, "restart": 0}[r["case"]])
            if r["case"].startswith("lossless-"):
                self.assertEqual((r["preroll"], r["edits"], r["common_sync"]),
                                 ("0", "0", r["frames"]))
            if r["edits"] == "0":
                self.assertEqual((r["libheif"], r["ffmpeg"]), ("exact", "exact"))
                if r["source"].endswith(".avif"):
                    self.assertEqual(r["chromium_canvas"], "exact")
                if r["ffmpeg_aux"] != "no-alpha":
                    self.assertEqual(r["ffmpeg_aux"], "exact")
                    self.assertEqual(r["libheif_alpha"],
                                     "exact" if r["handler"] == "pict" else "missing")
            if r["case"] == "loop":
                one = cases[r["source"], "once", r["handler"]]
                self.assertEqual(int(r["media_bytes"]), 2 * int(one["media_bytes"]))
                self.assertEqual((r["common_sync"], r["frames"]), ("2", "12"))

    def test_player_alpha_composites(self):
        path = "docs/sequence-export-alpha.csv"
        evidence = next(r.evidence for r in self.tables["features"] if r.name == "逐帧解码")
        self.assertIn(path, evidence.split())
        with (ROOT / path).open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 16)
        self.assertEqual({(r["source"], r["case"], r["handler"]) for r in rows},
                         set(product(("anim.heic", "alpha_video.avif"),
                                     ("loop", "start-loop", "lossless-start", "combined"),
                                     ("pict", "vide"))))
        for r in rows:
            self.assertEqual((r["rust_gst_a420"], r["gst_frames"]), ("exact", r["frames"]))
            self.assertEqual(r["ffmpeg_yuva420p"], "count" if r["case"] == "combined" else "exact")

    def test_legacy_alpha_and_depth_evidence(self):
        path = "docs/sequence-legacy-alpha.csv"
        for table, names in (
            ("features", ("轨道和时基", "逐帧解码", "轨道引用")),
            ("api", ("heif_track_has_alpha_channel", "heif_track_decode_next_image",
                     "heif_track_get_references_from_track")),
        ):
            evidence = {r.name: r.evidence.split() for r in self.tables[table]}
            for name in names:
                self.assertIn(path, evidence[name])
        with (ROOT / path).open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len({r["source"] for r in rows}), 7)
        self.assertEqual(len({(r["source"], r["frame"]) for r in rows}), 78)
        self.assertEqual(sum(int(r["seeks"]) for r in rows), 312)
        role = {key: [r for r in rows if r["role"] == key]
                for key in ("legacy", "alpha", "depth", "single")}
        self.assertEqual([len(group) for group in role.values()], [5, 53, 5, 15])
        for r in rows:
            legacy = r["role"] == "legacy"
            alpha = legacy or r["role"] == "alpha"
            self.assertEqual(r["rust"], "exact")
            self.assertEqual(r["strict"], "reject" if legacy else "exact")
            self.assertEqual(r["libheif"], "color-only" if legacy else "exact")
            self.assertEqual(r["libavif"], "full-alpha" if alpha else "no-alpha")
            self.assertEqual(r["chromium"], "native-alpha" if alpha else "opaque")
            self.assertEqual(len(r["full_alpha_sha256"]), 64 if alpha else 0)
            self.assertEqual(len(r["native_aux_sha256"]), 0 if r["role"] == "single" else 64)
            if alpha:
                self.assertEqual(r["native_aux_sha256"], r["canvas_alpha_sha256"])
        self.assertEqual(sum(r["native_aux_sha256"] != r["full_alpha_sha256"]
                             for r in role["alpha"]), 45)
        for r in role["legacy"]:
            self.assertEqual(r["source"], "star-animated-8bpc-with-alpha.avif")
            self.assertEqual(r["native_aux_sha256"], r["full_alpha_sha256"])
        # The two originals carry identical AV1 samples but different roles.
        alpha = [r for r in role["alpha"] if r["source"].startswith("colors-animated-")]
        keys = ("frame", "pts", "duration", "yuv_sha256", "native_aux_sha256")
        self.assertEqual([[r[k] for k in keys] for r in alpha],
                         [[r[k] for k in keys] for r in role["depth"]])

    def test_legacy_alpha_paired_controls(self):
        path = "docs/sequence-legacy-controls.csv"
        row = next(r for r in self.tables["features"] if r.name == "轨道引用")
        self.assertIn(path, row.evidence.split())
        with (ROOT / path).open() as f:
            cases = list(csv.DictReader(f))
        self.assertEqual(len(cases), 6)
        self.assertEqual(len({r["sha256"] for r in cases}), 6)
        self.assertEqual({(r["still_auxC"], r["handler"], r["auxi"]) for r in cases},
                         {(role, h, role if typed else "absent")
                          for role in ("alpha", "depth")
                          for h, typed in (("auxv", False), ("pict", False), ("pict", True))})
        for r in cases:
            alpha = (r["still_auxC"], r["handler"], r["auxi"]) == ("alpha", "pict", "absent")
            self.assertEqual(r["rust_compat"], "alpha" if alpha else "rejected")
            self.assertEqual(r["libheif"], "color-only")
            typed_depth = r["auxi"] == "depth"
            self.assertEqual(r["libavif"], "color-only" if typed_depth else "alpha")
            self.assertEqual(r["chromium"], "opaque" if typed_depth else "alpha")

    def test_external_sequence_players(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("轨道和时基", "原始样本", "逐帧解码", "序列编码", "轨道引用"):
            self.assertIn("docs/sequence-players.csv", features[name].evidence.split())
        api = {r.name: r for r in self.tables["api"]}
        for name in ("heif_track_decode_next_image", "heif_track_has_alpha_channel",
                     "heif_track_get_number_of_repetitions"):
            self.assertIn("docs/sequence-players.csv", api[name].evidence.split())
        with (ROOT / "benchmarks/sequence/player-samples.csv").open() as f:
            samples = list(csv.DictReader(f))
        with (ROOT / "docs/sequence-players.csv").open() as f:
            rows = list(csv.DictReader(f))
        original = [r for r in rows if r["case"] == "original"]
        self.assertEqual(len({s["sha256"] for s in samples}), 12)
        self.assertEqual({r["source"] for r in original}, {s["file"] for s in samples})
        self.assertEqual(sum(s["layout"] != "single" for s in samples), 9)
        self.assertEqual(sum(bool(r["playbin"]) for r in original), 12)
        self.assertEqual(sum(int(r["rust_frames"]) for r in original), 508)
        self.assertEqual([r["source"] for r in original if r["rust"] != "exact"],
                         ["star-animated-8bpc-with-alpha.avif"])
        derived = [r for r in rows if r["case"] != "original"]
        keys = {(r["source"], r["handler"], r["case"]) for r in derived}
        self.assertEqual(keys, set(product(("anim.heic", "alpha_video.avif"), ("pict", "vide"),
                                           ("plain", "start", "leading", "middle",
                                            "loop", "expanded", "combined"))))
        self.assertEqual((len(original), len(derived)), (17, 28))
        for r in derived:
            self.assertEqual((r["rust"], r["rust_frames"]), ("exact", r["frames"]))
            self.assertEqual(r["libheif"].startswith("color-only/"), r["handler"] == "vide")
            if r["handler"] == "pict":
                self.assertEqual(r["playbin"], "no-stream")
            for player in ("ffmpeg", "ffplay", "playbin"):
                if r[player] != "no-stream" and r["case"] in ("loop", "expanded"):
                    self.assertEqual(r[player + "_frames"], "6" if r["case"] == "loop" else "12")

    def test_sequence_timeline_and_description_switches(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("轨道和时基", "原始样本", "逐帧解码", "序列编码", "轨道引用"):
            self.assertIn("docs/sequence-timeline.csv", features[name].evidence.split())
        with (ROOT / "docs/sequence-timeline.csv").open() as f:
            rows = list(csv.DictReader(f))
        keys = {(r["codec"], r["bits"], r["switch"], r["case"]) for r in rows}
        self.assertEqual((len(keys), len(rows)), (144, 144))
        self.assertEqual(sum(int(r["frames"]) for r in rows), 1452)
        self.assertEqual(sum(int(r["rust_seeks"]) for r in rows), 8712)
        self.assertEqual(sum(r["switch"] == "1" for r in rows), 72)
        self.assertEqual(sum(bool(r["libheif_flat"]) for r in rows), 84)
        self.assertEqual(sum(int(r["libheif_flat_frames"] or 0) for r in rows), 768)
        self.assertEqual(sum(r["ffmpeg_edit"] == "pixels" for r in rows), 18)
        for r in rows:
            self.assertEqual(r["rust"], "exact")
            self.assertEqual(int(r["rust_seeks"]), int(r["frames"]) * 6)
            for name in ("libheif", "ffmpeg"):
                self.assertEqual(r[name + "_raw"], "exact")
                self.assertEqual(r[name + "_raw_frames"], "9")
                self.assertEqual(r[name + "_edit"] == "exact", r["case"] == "plain")
                self.assertEqual(bool(r[name + "_flat"]), r["case"] in (
                    "fraction", "half", "double", "dwell", "ramp", "tail", "tail-boundary"))
                if r[name + "_flat"]:
                    self.assertEqual(r[name + "_flat"], "exact")
                    self.assertEqual(r[name + "_flat_frames"], r["frames"])

    def test_sequence_covers_depth_and_premultiplication(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("动画独立封面", "序列编码", "轨道引用", "原始样本", "逐帧解码"):
            self.assertIn("docs/sequence-auxiliary.csv", features[name].evidence.split())
        with (ROOT / "docs/sequence-auxiliary.csv").open() as f:
            rows = list(csv.DictReader(f))
        keys = {(r["codec"], r["writer"], r["bits"], r["cover"], r["alpha"], r["depth"])
                for r in rows}
        self.assertEqual((len(keys), len(rows)), (166, 166))
        direct = [r for r in rows if r["writer"] != "reference-retag"]
        self.assertEqual(len(direct), 160)
        self.assertEqual(sum(int(r["frames"]) for r in direct), 1440)
        self.assertEqual(sum(int(r["rust_seeks"]) for r in direct), 5760)
        self.assertEqual(sum(int(r["depth"]) for r in direct), 74)
        self.assertEqual(sum(r["alpha"] == "premultiplied" for r in direct), 100)
        self.assertEqual(sum(r["changed_source_bytes"] != "0" for r in direct), 8)
        for r in rows:
            self.assertEqual((r["cover_pixels"], r["movie_pixels_and_timing"]), ("exact", "exact"))
            self.assertEqual((r["frames"], r["duration_ms"], r["rust_seeks"]), ("9", "334", "36"))
            prem = r["alpha"] == "premultiplied"
            self.assertEqual(r["prem_reference"], "exact" if prem else "")
            self.assertEqual((r["rust_frame_prem"], r["libheif_frame_prem"]), (str(int(prem)), "0"))
            self.assertEqual(r["depth_pixels"], "exact" if r["depth"] == "1" else "")
            if r["writer"] == "rust":
                self.assertEqual(r["changed_source_bytes"], "0")
            if r["writer"] == "reference":
                self.assertEqual(r["depth"], "0")
            if r["writer"] == "reference-retag":
                self.assertEqual((r["depth"], r["alpha"]), ("1", "absent"))

    def test_heic_open_gop_pyramid_limits_and_alpha(self):
        with (ROOT / "docs/sequence-pyramid-limits.csv").open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 45)
        self.assertEqual({(int(r["depth"]), int(r["max_b"])) for r in rows},
                         {(d, b) for d in (8, 10, 12) for b in range(2, 17)})
        self.assertEqual(sum(int(r["frames"]) for r in rows), 1035)
        for r in rows:
            count = int(r["max_b"])
            self.assertEqual(int(r["interval"]), 2 * (count + 1))
            self.assertEqual(int(r["frames"]), int(r["interval"]) + 3)
            self.assertEqual((r["alpha"], r["cra"], int(r["rasl"])), ("1", "1", count))
            self.assertGreater(int(r["reference_b"]), 0)
            self.assertGreater(min(int(r["shift"]), int(r["alpha_shift"])), 0)
            self.assertEqual((r["rust"], r["ffmpeg"]), ("exact", "exact"))

    def test_heic_closed_gop_sizes_and_lossless_high_depth_alpha(self):
        feature = next(r for r in self.tables["features"] if r.name == "HEIC B 帧写入")
        self.assertIn("docs/sequence-gops.csv", feature.evidence.split())
        with (ROOT / "docs/sequence-gops.csv").open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 48)
        self.assertEqual({(int(r["max_b"]), int(r["depth"]), int(r["alpha"])) for r in rows},
                         {(b, d, a) for b in range(1, 17) for d, a in ((8, 0), (10, 1), (12, 1))})
        for row in rows:
            b = int(row["max_b"])
            interval = b + 2
            self.assertEqual((row["codec"], row["writer"], row["clock"], row["quality"]),
                             ("heic", "rust", "vfr", "lossless"))
            self.assertEqual(int(row["interval"]), interval)
            self.assertEqual(int(row["frames"]), 2 * interval + 3)
            self.assertEqual(int(row["b_pictures"]), 2 * b + 1)
            for key in ("reference", "rust", "ffmpeg", "cover"):
                self.assertEqual(row[key], "exact")
            offsets = list(map(int, row["ctts_v1"].split()))
            self.assertEqual(len(offsets), int(row["frames"]))
            for start in (0, interval):
                self.assertEqual(offsets[start], 0)
                self.assertGreater(offsets[start + 1], 0)
                self.assertTrue(all(x < 0 for x in offsets[start + 2:start + interval]))
            self.assertEqual(offsets[-3], 0)
            self.assertGreater(offsets[-2], 0)
            self.assertLess(offsets[-1], 0)

    def test_heic_sequence_evidence_and_limits(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("轨道和时基", "原始样本", "逐帧解码", "轨道引用"):
            row = features[name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            for path in ("docs/heic-sequence.csv", "docs/heic-sequence.zh-CN.md",
                         "docs/heic-seek.zh-CN.md", "docs/heic-seek.csv", "docs/heic-seek-aux.csv",
                         "benchmarks/heic-public/seek.py", "benchmarks/heic-public/seek_aux.py",
                         "docs/heic-reorder.zh-CN.md", "docs/heic-reorder.csv",
                         "benchmarks/heic-public/reorder.py", "benchmarks/heic-public/test_reorder.py",
                         "crates/heif-core/src/sequence/composition.rs",
                         "crates/heif-heic/tests/sequence/reorder.rs",
                         "crates/heif-heic/src/sequence/seek.rs", "crates/heif-heic/src/hevc/restart.rs",
                         "crates/heif-core/src/sequence/hevc.rs", "crates/heif-heic/tests/sequence.rs",
                         "benchmarks/heic-public/sequence.py", "benchmarks/heic-public/reference.cc"):
                self.assertIn(path, row.evidence.split())
        self.assertIn("HeicTrack::samples", features["原始样本"].gap)
        for text in ("ctts v0/v1", "cslg", "DTS", "原始 CTS"):
            self.assertIn(text, features["轨道和时基"].gap)
        for text in ("composition_time", "decode_duration", "122 个主轨物理样本"):
            self.assertIn(text, features["原始样本"].gap)
        self.assertIn("17 帧公开 Alpha", features["轨道引用"].gap)
        self.assertIn("thumbnail_track", features["轨道引用"].gap)
        self.assertIn("36 个自制三轨位置", features["轨道引用"].gap)
        for text in ("heif_heic::SequenceDecoder", "24 帧", "FFmpeg", "heif_heic::SequenceCursor",
                     "550 个位置", "last_seek_start", "298 个位置", "14 个位置", "ctts",
                     "118 个位置", "708 次跳转", "RASL", "RADL", "10 个位置原版缺帧"):
            self.assertIn(text, features["逐帧解码"].gap)
        self.assertNotIn("docs/heic-sequence.csv", features["序列编码"].evidence.split())
        api = {r.name: r for r in self.tables["api"]}
        for name in ("heif_track_decode_next_image", "heif_track_get_timescale",
                     "heif_image_get_duration", "heif_track_get_next_raw_sequence_sample"):
            self.assertEqual((api[name].implementation, api[name].verification), ("已实现", "已验证"))
            self.assertIn("docs/c-sequences.csv", api[name].evidence.split())
            self.assertIn("docs/heic-sequence.csv", api[name].evidence.split())
            self.assertIn("docs/heic-seek.csv", api[name].evidence.split())
            self.assertIn("docs/heic-reorder.csv", api[name].evidence.split())
        options = {r.name: r for r in self.tables["config"] if r.group == "heif_decoding_options"}
        self.assertIn("docs/heic-sequence.csv", options["num_codec_threads"].evidence.split())
        self.assertIn("HEIC 保留 ctts 重排", options["ignore_sequence_editlist"].gap)

    def test_avif_straight_alpha_is_an_explicit_display_path(self):
        features = {row.name:row for row in self.tables["features"]}
        for name in ("AVIF 裁剪", "实验性金字塔", "AV1 配置", "AVIF ISO HDR 合成"):
            row = features[name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn("docs/avif-triage.csv", row.evidence.split())
        self.assertNotIn("crates/heif-avif/tests/alpha_gain.rs", features["逐帧解码"].evidence.split())
        for name in ("AVIF ISO HDR 合成", "Alpha 通道", "网格解码"):
            evidence = features[name].evidence.split()
            for path in ("crates/heif-avif/tests/alpha_gain.rs", "crates/native/hdr/alpha.rs",
                         "benchmarks/avif-gain/alpha-libavif.py", "docs/avif-alpha.csv"):
                self.assertIn(path, evidence)
        hdr = features["AVIF ISO HDR 合成"].gap
        for path in ("crates/native/hdr/libavif.rs", "crates/heif-avif/src/gain_scale.rs",
                     "docs/avif-hdr-compat.csv", "docs/avif-hdr.csv", "docs/avif-hdr-stages.csv"):
            self.assertIn(path, features["AVIF ISO HDR 合成"].evidence.split())
        for term in ("decode_iso_hdr_rgba_with_options", "直通 Alpha", "1/8", "预乘 HDR",
                     "decode_iso_hdr_rgba_libavif", "YUV 缩放", "SDR 白截幅"):
            self.assertIn(term, hdr)

    def test_transparent_gain_files_and_renders(self):
        features = {r.name: r for r in self.tables["features"]}
        for name in ("预乘 Alpha", "Alpha 通道", "AVIF ISO 增益图封装", "AVIF ISO HDR 合成", "网格编码", "网格解码"):
            self.assertIn("docs/gain-alpha.csv", features[name].evidence.split())
        self.assertIn("decode_hdr_rgba_with_threads", features["HEIC Apple 增益图解码"].gap)
        self.assertIn("heic_alpha_grid", features["网格解码"].gap)
        self.assertIn("encode_iso_gain_map_with_alpha_and_tile_workers", features["网格编码"].gap)
        self.assertIn("同位深", features["AVIF ISO 增益图封装"].gap)
        codecs = {(r.kind, r.name): r for r in self.tables["codecs"]}
        for key in (("解码", "libde265"), ("解码", "dav1d"), ("编码", "x265"), ("编码", "libaom")):
            self.assertIn("docs/gain-alpha.csv", codecs[key].evidence.split())
        with (ROOT / "docs/gain-alpha.csv").open(newline="") as f:
            renders = list(csv.DictReader(f))
        expected = set(product(("heic", "avif"), ("sdr", "pq", "hlg"), ("8", "10", "12"),
                               ("straight", "prem"), ("1", "3"), ("1", "4"), ("straight", "prem")))
        # The two thread budgets must also produce identical pixel hashes.
        digests = {}
        for r in renders:
            key = tuple(r[k] for k in ("codec", "transfer", "alpha_bits", "input", "gain_channels", "threads", "output"))
            self.assertIn(key, expected)
            expected.remove(key)
            self.assertEqual(r["color_bits"], "8" if r["transfer"] == "sdr" else "10")
            self.assertEqual((r["gain_width"], r["gain_height"]),
                             ("64", "32") if r["gain_channels"] == "1" else ("54", "27"))
            self.assertEqual(r["base_tiles"], "2" if r["transfer"] == "sdr" and r["gain_channels"] == "3" else "1")
            self.assertEqual(int(r["pixels"]), 128 * 64)
            for field in ("native_alpha", "flag", "metadata", "base", "gain", "rgba16"):
                self.assertEqual(r[field + "_equal"], "True")
            self.assertRegex(r["rgba16_sha256"], "^[0-9a-f]{64}$")
            self.assertEqual(digests.setdefault(key[:5] + key[6:], r["rgba16_sha256"]), r["rgba16_sha256"])
        self.assertFalse(expected)

    def test_transparent_gain_interoperability(self):
        with (ROOT / "docs/gain-alpha-apple.csv").open(newline="") as f:
            apple = list(csv.DictReader(f))
        self.assertCountEqual(((r["gain_layout"], r["alpha_bits"], r["prem"]) for r in apple),
                              product(("coded", "grid"), ("8", "12"), ("0", "1")))
        for r in apple:
            for key in ("native_alpha", "gain_y8", "compat_rgba8", "compat_rgba10_le", "hdr_1_vs_4", "hdr_alpha16"):
                self.assertEqual(r[key], "exact")
            self.assertIn(int(r["hdr_rgb16_max_abs"]), (0, 1))

        with (ROOT / "docs/gain-alpha-libavif.csv").open(newline="") as f:
            avif = list(csv.DictReader(f))
        self.assertCountEqual(((r["transfer"], r["alpha_bits"], r["input"], r["gain_channels"]) for r in avif),
                              product(("sdr", "pq", "hlg"), ("8", "10", "12"), ("straight", "prem"), ("1", "3")))
        for r in avif:
            for key in ("alpha_present", "flag_equal", "gain_present"):
                self.assertEqual(r[key], "True")
            self.assertEqual(r["color_bits"], "8" if r["transfer"] == "sdr" else "10")
            if r["alpha_bits"] == r["color_bits"]:
                self.assertEqual(r["decode"], "AVIF_RESULT_OK")
                self.assertGreater(int(r["flipped_partial_rgb_pixels"]), 0)
                for key in ("native_alpha_equal", "gain_equal", "rgba16_replay_equal"):
                    self.assertEqual(r[key], "True")
            else:
                self.assertEqual(r["decode"], "AVIF_RESULT_DECODE_ALPHA_FAILED")
                self.assertFalse(r["rgba16_replay_equal"])

    def test_iso_gain_encoding_and_grid_writes_remain_scoped(self):
        features = {r.name: r for r in self.tables["features"]}
        grid = features["网格编码"]
        self.assertEqual((grid.implementation, grid.verification, grid.phase),
                         ("部分实现", "局部验证", "P19"))
        self.assertIn("docs/p16/gain.csv", grid.evidence.split())
        for term in ("HEIC", "ISO 21496-1", "encode_iso_gain_map", "derive_iso_gain_map",
                     "mux_iso_gain_map_grid", "逐块追加", "AVIF"):
            self.assertIn(term, grid.gap)
        for path in ("crates/heif-core/tests/pair/gain.rs", "crates/heif-heic/tests/encode_gain.rs",
                     "benchmarks/heic-gain/reference.cc", "benchmarks/heic-gain/run.py",
                     "docs/heic-gain-encode.zh-CN.md"):
            self.assertIn(path, grid.evidence.split())
        self.assertIn("IsoGainMapMetadata::to_tmap", features["图像引用"].gap)
        self.assertIn("IsoEncodeOptions.alternate", features["NCLX 写入"].gap)
        self.assertEqual(features["独立图块"].implementation, "部分实现")
        api = {r.name: r for r in self.api_at_p135}
        for name in ("encode_grid", "add_grid_image", "add_image_tile"):
            item = api["heif_context_" + name]
            self.assertEqual((item.implementation, item.verification), ("部分实现", "局部验证"))
            self.assertIn("docs/c-derived.csv", item.evidence.split())
            self.assertIn("mux_iso_gain_map_grid", item.gap)
        self.assertFalse(any("encode_iso_" in name for name in api))
        codecs = {r.name: r for r in self.tables["codecs"] if r.kind == "编码"}
        self.assertIn("encode_iso_gain_map", codecs["x265"].gap)
        self.assertIn("encode_iso_gain_map", codecs["libaom"].gap)
        config = {(r.group, r.name): r for r in self.tables["config"]}
        for field in ("quality", "lossless"):
            self.assertIn("IsoEncodeOptions", config["x265", field].gap)
            self.assertIn("IsoEncodeOptions", config["aom", field].gap)
        cases = {r.origin: r for r in self.tables["test-cases"]}
        for line in (249, 260):
            self.assertEqual(cases[f"tests/encode_grid.cc#L{line}"].implementation, "部分移植")
        self.assertEqual(cases["tests/encode_grid.cc#L237"].implementation, "未移植")
        overview = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("derive_iso_gain_map", "encode_iso_gain_map", "encode_iso_gain_map_with_tile_workers",
                     "mux_iso_gain_map_grid",
                     "IsoGainMapMetadata::to_tmap", "heic-gain-encode.zh-CN.md", "隐藏增益图"):
            self.assertIn(term, overview)
        self.assertNotIn("增益图编码、任意 ICC 输出配置", overview)

    def test_static_hdr_queries_and_c_handle_setters(self):
        features = {r.name: r for r in self.tables["features"]}
        api = {r.name: r for r in self.api_at_p135}
        for name, box, field in (("内容亮度", "clli", "content_light_level"),
                                 ("母版显示", "mdcv", "mastering_display_colour_volume")):
            row = features[name]
            self.assertEqual((row.implementation, row.verification, row.phase), ("部分实现", "局部验证", "P9"))
            for term in ("ImageIndex::hdr_metadata", box, "写入"):
                self.assertIn(term, row.gap)
            for path in ("crates/heif-core/src/item/hdr.rs", "crates/heif-core/tests/items/hdr.rs",
                         "benchmarks/heic-iso/metadata/check.py", "benchmarks/heic-iso/metadata/reference.cc"):
                self.assertIn(path, row.evidence.split())
            for prefix in ("image", "image_handle"):
                for operation in ("get", "has", "set"):
                    item = api[f"heif_{prefix}_{operation}_{field}"]
                    expected = ("已实现", "已验证") if (prefix, operation) == ("image", "set") else ("部分实现", "局部验证")
                    self.assertEqual((item.implementation, item.verification), expected)
                    self.assertEqual("ImageIndex::hdr_metadata" in item.gap,
                                     prefix == "image_handle" and operation != "set")
        decode = api["heif_mastering_display_colour_volume_decode"]
        self.assertIn("MasteringDisplayColourVolume::decode", decode.gap)
        self.assertEqual((decode.implementation, decode.verification), ("已实现", "已验证"))
        overview = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("65,536", "6 个合成容器", "主图与 `tmap` 分开查询"):
            self.assertIn(term, overview)

    def test_display_headroom_and_primaries_do_not_imply_tone_mapping(self):
        features = {r.name: r for r in self.tables["features"]}
        for name, term in (("网格解码", "decode_iso_hdr_with_options"), ("图块并发", "IsoHdrOptions.threads"),
                           ("NCLX 读取", "HdrPrimaries::from_grid"), ("ICC 配置", "D50")):
            row = features[name]
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertIn(term, row.gap)
            self.assertIn("crates/heif-heic/tests/hdr/display.rs", row.evidence.split())
        self.assertEqual(features["HDR 转 SDR"].implementation, "部分实现")
        api = {r.name: r for r in self.api_at_p135}
        self.assertIn("decode_iso_hdr_with_options", api["heif_decode_image"].gap)
        self.assertIn("IsoHdrOptions.threads", api["heif_context_set_max_decoding_threads"].gap)
        for profile in ("nclx", "raw"):
            self.assertIn("HdrPrimaries::from_grid", api[f"heif_image_handle_get_{profile}_color_profile"].gap)
        overview = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("heic-display.zh-CN.md", "--display-bt2020", "0 档直接使用", "线性 BT.2020",
                     "10 张华为与 9 张 iPhone", "三组参数手机原生实拍"):
            self.assertIn(term, overview)

    def test_bt2020_simd_retains_scalar_and_budget_evidence(self):
        features = {r.name: r for r in self.tables["features"]}
        grid = features["网格解码"]
        self.assertIn("AVX2", grid.gap)
        self.assertIn("标量路径", grid.gap)
        self.assertIn("解码面面积", features["图块并发"].gap)
        for path in ("crates/native/hdr/avx2.rs", "crates/native/hdr/fractional.rs",
                     "crates/native/hdr/avx2/tests.rs", "docs/heic-bt2020.zh-CN.md"):
            self.assertIn(path, grid.evidence.split())
        overview = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        self.assertIn("heic-bt2020.zh-CN.md", overview)

    def test_neon_and_three_channel_gamut_scope(self):
        features = {r.name: r for r in self.tables["features"]}
        grid = features["网格解码"]
        for term in ("ARM64 NEON", "AVX2", "逐通道", "三组参数的非整数缩放", "PQ HDR 底图反向映射", "HdrPrimaries::from_tmap", "双精度回退"):
            self.assertIn(term, grid.gap)
        self.assertIn("系统页大小", features["图块并发"].gap)
        for file in ("hdr/neon.rs", "hdr/neon/fractional.rs", "hdr/neon/tests.rs",
                     "hdr/rgb/vector/avx2.rs", "hdr/rgb/vector/neon.rs", "hdr/rgb/vector/tests.rs"):
            self.assertIn("crates/native/" + file, grid.evidence.split())
        self.assertIn("benchmarks/heic-iso/native.py", grid.evidence.split())
        text = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("heic-neon.zh-CN.md", "QEMU 只作功能验证", "OpenHarmony", "Sony"):
            self.assertIn(term, text)

    def test_iso_reverse_and_alternate_are_scoped_to_controlled_heic(self):
        grid = next(r for r in self.tables["features"] if r.name == "网格解码")
        self.assertIn("四个派生用例", grid.gap)
        for path in ("crates/native/hdr/applied.rs", "crates/native/hdr/applied/avx2.rs",
                     "crates/native/hdr/applied/neon.rs", "benchmarks/heic-iso/variants.py",
                     "benchmarks/heic-iso/test_variants.py", "docs/heic-iso-advanced.zh-CN.md"):
            self.assertIn(path, grid.evidence.split())
        api = {r.name: r for r in self.api_at_p135}
        self.assertIn("反向映射", api["heif_decode_image"].gap)
        self.assertIn("HdrPrimaries::from_tmap", api["heif_image_handle_get_nclx_color_profile"].gap)
        self.assertIn("alternate_icc_profile", api["heif_image_handle_get_raw_color_profile"].gap)
        overview = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("heic-iso-advanced.zh-CN.md", "24/11", "203 cd/m²", "use_base_colour_space = 0"):
            self.assertIn(term, overview)

    def test_iso_main10_keeps_phone_and_synthetic_coverage_separate(self):
        grid = next(r for r in self.tables["features"] if r.name == "网格解码")
        for term in ("10 位 BT.2020 HLG", "203 cd/m²", "只验证 RGB10 解码", "10 位 HDR 反向实拍"):
            self.assertIn(term, grid.gap)
        for path in ("benchmarks/heic-iso/fixtures/hdr10.py", "benchmarks/heic-iso/fixtures/seine.py",
                     "docs/heic-iso10.zh-CN.md"):
            self.assertIn(path, grid.evidence.split())
        api = {r.name: r for r in self.api_at_p135}
        for term in ("10 位 BT.2020 HLG", "decode_wide_with_threads"):
            self.assertIn(term, api["heif_decode_image"].gap)
        overview = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("1000 cd/m²", "RGB10 条带", "尚无确认的手机原生 10 位反向样本"):
            self.assertIn(term, overview)

    def test_icc_inputs_and_hdr_file_encoding_are_distinct(self):
        features = {r.name: r for r in self.tables["features"]}
        api = {r.name: r for r in self.api_at_p135}
        for name, term in (("ICC 配置", "IccLut"), ("NCLX 写入", "9/18/9"),
                           ("网格解码", "into_bt2020_10bit_with_threads")):
            self.assertIn(term, features[name].gap)
            self.assertIn("docs/heic-icc.zh-CN.md", features[name].evidence)
            self.assertEqual(features[name].verification, "局部验证")
        self.assertIn("FPXR", features["ICC 配置"].gap)
        self.assertIn("A2B0", api["heif_image_handle_get_raw_color_profile"].gap)
        self.assertIn("encode_hdr_with_threads", api["heif_context_encode_image"].gap)
        self.assertIn("crates/heif-heic/tests/encode_hdr.rs", api["heif_context_encode_image"].evidence)
        overview = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("mft1", "mft2", "HEIC 不透明单图", "heic-icc.zh-CN.md"):
            self.assertIn(term, overview)

    def test_rgb_and_vendor_hdr_remain_scoped_to_heic_rust_extensions(self):
        features = {r.name: r for r in self.tables["features"]}
        grid = features["网格解码"]
        for term in ("decode_iso_gain_map_rgb", "三组参数", "OppoGainMap::parse", "jxrs",
                     "decode_oppo_gain_map", "decode_oppo_hdr", "local.uhdr.gainmap.data"):
            self.assertIn(term, grid.gap)
        for path in ("crates/native/hdr/rgb.rs", "crates/native/hdr/oppo.rs",
                     "crates/heif-core/tests/items/embedded.rs", "benchmarks/heic-iso/check-reference.py"):
            self.assertIn(path, grid.evidence.split())
        for name in ("旋转", "镜像"):
            self.assertIn("RGB8 增益图", features[name].gap)
        for term in ("IsoGainMapDiagnostics::inspect", "VividGainMapDiagnostics", "零分母", "ImageIndex::vivid_layout", "HuaweiGainMap::parse"):
            self.assertIn(term, features["图像引用"].gap)
        options = {r.name: r for r in self.tables["config"] if r.group == "heif_decoding_options"}
        for term in ("非整数缩放", "decode_huawei_hdr", "HuaweiGainCurve", "未恢复原厂曲线"):
            self.assertIn(term, grid.gap)
        self.assertIn("crates/heif-heic/tests/huawei.rs", grid.evidence.split())
        for name in ("decode_iso_gain_map_rgb_with_threads", "decode_oppo_hdr_with_threads",
                     "decode_huawei_hdr_with_threads"):
            self.assertIn(name, features["图块并发"].gap)
            self.assertIn(name, options["num_library_threads"].gap)
        api = {r.name: r for r in self.api_at_p135}
        self.assertFalse(any("oppo" in name or "vivid" in name or "huawei" in name for name in api))
        self.assertIn("decode_oppo_hdr", api["heif_decode_image"].gap)
        self.assertIn("IsoGainMapDiagnostics", api["heif_context_get_item_references"].gap)
        codecs = {r.name: r for r in self.tables["codecs"] if r.kind == "解码"}
        self.assertIn("libturbojpeg", codecs["libde265"].gap)
        self.assertNotIn("OPPO", codecs["dav1d"].gap)
        overview = outputs(self.latest)[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("heic-iso-rgb.zh-CN.md", "decode_iso_gain_map_rgb", "19 张有本地记录", "6 张缺失",
                     "显式启用", "5 个零分母", "不合成 HDR", "heic-huawei.zh-CN.md",
                     "decode_huawei_sdr_with_threads", "未恢复原厂曲线"):
            self.assertIn(term, overview)
        self.assertNotIn("但不支持 HDR 合成", overview)

    def test_review_keys_and_evidence_are_checked(self):
        tables = {k: list(rows) for k, rows in self.tables.items()}
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "statuses.tsv"
            path.write_text("api\tC 函数\tmissing\tstale\tunknown#L1\n")
            with self.assertRaisesRegex(ValueError, "Unknown"):
                apply_status(tables, path)
        tables["features"][0] = replace(tables["features"][0], evidence="", verification="已验证",
                                        implementation="已实现")
        with self.assertRaisesRegex(ValueError, "Missing evidence"):
            validate(tables, self.data)

    def test_csv_and_searchable_report_round_trip(self):
        docs = outputs(self.latest)
        overview = docs[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("p6-native.zh-CN.md", "Q0", "Q10", "FFmpeg", "libde265",
                     "p6-buffers.zh-CN.md", "caller_buffer_bytes", "buffer_setup_ns",
                     "planar_input_capacity", "PlanarInfo::required_bytes",
                     "p6-12bit.zh-CN.md", "with_decoded_planes", "低 12 位", "12 位编码",
                     "[P7 第四批](p7-relationships.zh-CN.md)", "多辅助图过滤"):
            self.assertIn(term, overview)
        for table, rows in self.latest.items():
            values = list(csv.reader(docs[DEST / f"{table}.csv"].splitlines()))
            self.assertEqual(values[0], COLUMNS)
            self.assertEqual(values[1:], [list(astuple(r)) for r in rows])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "matrix.html"
            render_html(self.latest, path)
            script = path.read_text().split("const data = ", 1)[1].split(";\n", 1)[0]
            embedded = json.loads(script)
            self.assertEqual(list(self.latest), list(embedded["rows"]))
            published = docs[DEST.parent / "feature-audit.csv"]
            self.assertEqual(embedded["assessment"], list(csv.DictReader(published.splitlines())))
            self.assertEqual(embedded["fields"], next(csv.reader(published.splitlines())))
            self.assertEqual(embedded["reasons"], embedded["fields"][-6:])
            self.assertEqual(len(embedded["audit"]), len(historical_features()))
            self.assertEqual(Counter(r["批次"] for r in embedded["audit"]),
                             {"P23.1": 2, "P23.2": 10, "P23.3": 9, "P23.4": 6, "P23.5": 69})
            with (ROOT / "docs/p23/direct.csv").open(newline="") as stream:
                self.assertEqual(embedded["calls"], list(csv.DictReader(stream)))
            with (ROOT / "docs/c-abi-rust.csv").open(newline="") as stream:
                functions = {r["name"] for r in csv.DictReader(stream) if r["elf_type"] == "FUNC"}
            self.assertTrue(functions <= {r[2] for r in embedded["rows"]["api"]})
            self.assertEqual(len(functions), 465)
            self.assertEqual(Counter((r["arch"], r["symbol"]) for r in embedded["calls"]),
                             Counter(product(("aarch64", "x86_64"), functions)))
            self.assertEqual({(r["模块"], r["条目"]) for r in embedded["audit"]},
                             set(historical_features()))
            self.assertNotIn("<", script)
