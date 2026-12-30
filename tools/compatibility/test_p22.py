# SPDX-License-Identifier: LGPL-3.0-or-later
"""Protect the P22 compatibility evidence and distinguish observations from net passes."""

from collections import Counter, defaultdict
import csv
from hashlib import sha256
from itertools import product
import unittest

from catalog import ROOT
from review import p22_audit, p219_audit

HERE = ROOT / "docs" / "p22"
ARCHES = ("aarch64", "x86_64")
VERSIONS = ("3.3.0", "3.4.0-dev")


def read(stem):
    with (HERE / f"{stem}.csv").open(newline="") as file:
        return list(csv.DictReader(file))


def total(rows, column):
    return sum(int(r[column]) for r in rows)


class P22(unittest.TestCase):
    def test_scope(self):
        def key(row):
            return row["模块"], row["条目"]

        old = {key(r): r for r in p219_audit()}
        current = {key(r): r for r in p22_audit()}
        features = {key(r): r for r in read("../compatibility/features") if r["实现状态"] == "部分实现"}
        self.assertEqual(len(current), 96)
        self.assertEqual(current.keys(), old.keys())
        self.assertEqual(current.keys(), features.keys())
        added = Counter()
        for k, record in current.items():
            links = features[k]["本仓库证据"].split()
            self.assertIn("docs/p22/review.csv", links)
            self.assertIn("docs/p219/review.csv", links)
            if record == old[k]:
                continue
            added[record["批次"]] += 1
            self.assertIn(record["本次核验范围"], features[k]["Rust 对应或差距"])
            for path in record["对应报告或仓库路径"].split():
                self.assertIn(path, links)
        self.assertEqual(added, {"P22.1": 9, "P22.2": 12, "P22.3": 13, "P22.4": 3, "P22.5": 1})
        self.assertFalse(
            any("YCCK 明确拒绝" in r["Rust 对应或差距"] for r in read("../compatibility/codecs"))
        )

    def test_reports(self):
        historical = read("regression")
        self.assertEqual((len(historical), total(historical, "rows")), (197, 26700))
        self.assertEqual(len({(r["panel"], r["file"]) for r in historical}), 197)
        reference = (HERE.parent / "c-read.csv").read_bytes()
        self.assertEqual(
            [(r["panel"], r["sha256"]) for r in historical if r["file"] == "c-read.csv"],
            [("reports-" + arch, sha256(reference).hexdigest()) for arch in ARCHES],
        )
        exceptions = [r for r in read("../c-read") if r["result"] != "exact"]
        self.assertEqual(Counter(r["result"] for r in exceptions), {"both-rejected": 6, "only-rust": 1})
        report = (HERE.parent / "p22.zh-CN.md").read_text()
        for r in exceptions:
            filename = r["path"].split("/")[-1]
            (line,) = [line for line in report.splitlines() if filename in line and line.startswith("|")]
            for i, side in enumerate(("original", "rust"), 2):
                stage = {"read": "读取", "decode": "解码", "ok": "成功"}[r[side + "_stage"]]
                detail = (
                    r[side + "_error"] + "/" + r[side + "_suberror"] if stage != "成功" else "360×182"
                )
                self.assertEqual(line.split("|")[i], stage + " " + detail)
        panels = read("p22-pair")
        self.assertEqual((len(panels), total(panels, "rows_per_host")), (11, 296))
        for panel in panels:
            name = panel["panel"]
            self.assertEqual(len(read(name)), int(panel["rows_per_host"]))
            for arch in ARCHES:
                stem = "presentation-aarch64" if (name, arch) == ("presentation", "aarch64") else name
                data = (HERE / f"{stem}.csv").read_bytes()
                if name in ("p222-reader", "p222-prefix") and arch == "aarch64":
                    data = data.replace(b"\nLinux,x86_64,", b"\nLinux,aarch64,")
                self.assertEqual(sha256(data).hexdigest(), panel[arch + "_sha256"], (arch, name))
        self.assertEqual(read("public"), read("../p219/public"))
        self.assertEqual({r["arch"] for r in read("p13-native")}, set(ARCHES))
        for row in read("p13-native"):
            self.assertEqual((row["exports"], row["rust_tests"], row["frames"]), ("466", "129", "119"))

    def test_external_animation(self):
        for variant in ("input", "player", "time", "sync"):
            packets = [r for r in read("packets") if r["variant"] == variant]
            self.assertEqual(total(packets, "packets"), 789)
            self.assertTrue(all(r["packets"] == r["bytes_dts_pts_sync_equal"] for r in packets))
            self.assertEqual(total(packets, "duration_checked"), 789 if variant == "player" else 788)
        for stem in ("presentation", "presentation-aarch64"):
            rows = read(stem)
            self.assertEqual(total(rows, "seek_checks"), 174)
            inputs = {r["file"]: r for r in rows if r["variant"] == "input"}
            self.assertEqual(len(inputs), 6)
            self.assertEqual(total(inputs.values(), "frames"), 414)
            for row in rows:
                base = inputs[row["file"]]
                for k in ("frames", "pcm_samples", "pcm_sha256"):
                    self.assertEqual(row[k], base[k])
                self.assertEqual(row["pts_duration_equal"], row["frames"])
                miss = row["file"] == "switch.mov" and row["variant"] in ("time", "sync")
                self.assertEqual(int(row["frames"]) - int(row["visible_equal"]), 2 if miss else 0)
        self.assertTrue(all(r["upstream"] == r["planes_and_duration_equal"] for r in read("sequence-c")))
        players = read("players-local")
        self.assertEqual(
            [total(players, k) for k in ("frames", "gst_pts_pixels", "ffmpeg_frames")], [104, 104, 112]
        )
        for r in players:
            duplicate = r["gap_ms"] != "0" and r["fill"] == "0"
            self.assertEqual(int(r["ffmpeg_frames"]) - int(r["frames"]), 2 if duplicate else 0)

    def test_browser(self):
        web = read("web-routing")
        mono = [r for r in web if r["chroma"] == "400"]
        self.assertEqual((len(web), len(mono)), (81, 72))
        self.assertEqual({r["depth"] for r in mono}, {"8", "10", "12"})
        for r in mono:
            self.assertEqual(
                (r["preferred"], r["preferred_sha256"], r["native_error"]),
                ("wasm", r["reference_rgba_sha256"], ""),
            )
        for r in web:
            if r["chroma"] != "400":
                self.assertEqual(
                    (r["backend"], r["output_sha256"]), (r["preferred"], r["preferred_sha256"])
                )
        canvas = read("p223-canvas")
        self.assertEqual(len(canvas), 54)
        self.assertEqual(max(int(r["max_error"]) for r in canvas), 1)
        p3 = Counter(r["profile"] for r in canvas if r["observed"] == "display-p3")
        self.assertEqual(p3, {"chromium": 6})

    def test_native_clients(self):
        def result(row):
            return {k: v for k, v in row.items() if k not in ("os", "arch")}

        for panel, n in (("p222-prefix", 26), ("p222-reader", 60)):
            rows = read(panel)
            self.assertEqual(len(rows), n)
            for label, system, machine in [
                ("macos", "Darwin", "arm64"),
                ("windows", "Windows", "AMD64"),
            ]:
                other = read(f"{panel}-{label}")
                self.assertEqual({(r["os"], r["arch"]) for r in other}, {(system, machine)})
                self.assertEqual(list(map(result, rows)), list(map(result, other)))
        rows = read("p222-reader")
        initial = {r["codec"]: r["pixels"] for r in rows if r["operation"] == "ok"}
        self.assertEqual(len(set(initial.values())), 2)
        for r in rows:
            if r["input"] == "media" and r["operation"] == "rebind":
                self.assertEqual(r["pixels"] == initial[r["codec"]], r["library"] == "rust")
        for r in read("p222-thresholds"):
            self.assertEqual(
                int(r["first_warm"]) - int(r["first_cold"]),
                int(r["packet_b"]) if r["reader"] == "upstream" else 0,
            )
        for r in read("p222-sessions"):
            self.assertEqual(r["opened"], r["closed"])
            self.assertEqual(r["opened"], "2" if r["interrupted"] == "1" else "1")
        frames = {(r["reader"], r["api"]): r for r in read("p222-frames")}
        self.assertEqual(frames["upstream", "5"]["retained"], "7")
        for api in ("0", "5", "6"):
            row = frames["rust", api]
            self.assertEqual(
                (row["retained"], row["result"], row["retry_duration"]), ("2", "6/1000", "55")
            )

    def test_alpha_and_photos(self):
        groups = Counter()
        for r in read("p223-alpha"):
            self.assertEqual(
                (r["alpha_size"], r["base_size"], r["gain_size"]), ("91x79", "132x144", "88x96")
            )
            self.assertEqual((r["alpha_bits"] == "10"), (r["prem"] == "1"))
            self.assertEqual(len(r["rgba16_sha256"]), 64)
            groups[r["codec"], r["transfer"], r["alpha_bits"], r["stops"]] += 1
        cases = [("Pq", "8"), ("Pq", "10"), ("Hlg", "10"), ("Hlg", "12")]
        self.assertEqual(
            groups, {(c, t, b, s): 1 for c, (t, b), s in product(("heic", "avif"), cases, "012")}
        )
        for workers in ("1", "4"):
            shots = [r for r in read("photos") if r["workers"] == workers]
            self.assertEqual((total(shots, "photos"), total(shots, "pixels")), (15, 439955712))
            for channel in ("y8_exact", "rgb8_exact", "hdr16_exact", "across_modes"):
                self.assertTrue(all(r[channel] == r["photos"] for r in shots))
        lights = read("highlights")
        self.assertEqual(total(lights, "photos_above_white"), 15)
        self.assertEqual(total(lights, "above_white"), 124373438)

    def test_backends(self):
        conditional = []
        cases = []
        for arch in ARCHES:
            rows = read("conditional-" + arch)
            self.assertEqual(Counter(r["result"] for r in rows), {"ok": 78})
            simd = "neon" if arch == "aarch64" else "avx2"
            conditional.append([r for r in rows if r["group"] != simd])
            self.assertEqual(len(conditional[-1]), 76)
            codecs = read("p223-codecs-" + arch)
            cases.append(codecs)
            self.assertEqual(len(codecs), 24)
            self.assertEqual(
                Counter(r["comparison"] for r in codecs if r["backend"] == "jpeg"),
                {"CMYK-Pillow": 3, "YCCK-Pillow": 2, "centred": 1},
            )
            for r in codecs:
                if r["backend"] != "ffmpeg" or r["upstream"].startswith(("libheif-", "gray-")):
                    self.assertEqual(r["changed"], "0")
                elif r["comparison"] == "co-sited":
                    self.assertLessEqual(int(r["maximum"]), 2)
        self.assertEqual(conditional[0], conditional[1])
        for a, b in zip(*cases, strict=True):
            for key in ("case", "backend", "upstream", "comparison", "bytes", "maximum"):
                self.assertEqual(a[key], b[key])
            if a != b:
                self.assertEqual(a["backend"], "ffmpeg")
                self.assertIn(a["case"], ("go", "jpg-cmyk-2", "ycck"))

    def test_color_system(self):
        rows = read("p223-colorsync-macos")
        self.assertEqual(len(rows), 232)
        self.assertEqual(total(rows, "samples"), 34800)
        rejected = [r for r in rows if r["group"] == "system-rejected"]
        self.assertEqual(Counter(r["target"] for r in rejected), {"D7": 8, "D7-v3-no-id": 8})
        self.assertTrue(all(r["samples"] == "0" and not r["max_code16"] for r in rejected))
        for target, bound in (("sRGB", 180), ("Display-P3", 29)):
            active = [r for r in rows if r["target"] == target]
            self.assertEqual(total(active, "samples"), 5800)
            self.assertLessEqual(max(int(r["max_code16"]) for r in active), bound)
        control = read("p223-lcms")
        self.assertEqual((len(control), total(control, "samples")), (48, 34800))
        for r in control:
            self.assertLessEqual(int(r["max_code16"]), 13 if r["target"] == "D4" else 1)
            matches = [s for s in rows if all(s[k] == r[k] for k in ("target", "intent", "mode"))]
            if r["system"] == "system-rejected":
                self.assertEqual([s["group"] for s in matches], ["system-rejected"])
            else:
                self.assertEqual(total(matches, "samples"), int(r["samples"]))
                (white,) = [s for s in matches if s["group"] == "white"]
                self.assertEqual(r["rust_white"], white["rust_rgb"])

    def test_vvc_dispatch(self):
        arm = ("default", "scalar", "neon", "rdm", "sve", "sve2")
        # Inputs and the independent oracle must agree across every build and CPU.
        reference = {}
        for stem, modes in (
            ("vvc-dispatch-x86_64", arm[:2]),
            ("vvc-dispatch-aarch64", arm),
            ("vvc-aliasing", arm),
        ):
            results = defaultdict(list)
            for row in read(stem):
                key = row["encoder"], row["quality"], row["plane"]
                value = row["packet_sha256"], row["ffmpeg_sha256"]
                self.assertEqual(reference.setdefault(key, value), value)
                self.assertEqual(row["direct_sha256"] == row["ffmpeg_sha256"], row["different"] == "0")
                results[row["version"], row["dispatch"]].append(row)
            self.assertEqual(set(results), set(product(VERSIONS, modes)))
            for (version, mode), rows in results.items():
                self.assertEqual(len(rows), 27)
                self.assertEqual(len({(r["encoder"], r["quality"], r["plane"]) for r in rows}), 27)
                shifted = [r for r in rows if int(r["different"])]
                if stem == "vvc-dispatch-aarch64" and mode != "scalar":
                    self.assertEqual((len(shifted), total(rows, "different")), (16, 34011))
                    self.assertEqual(max(int(r["max_delta"]) for r in shifted), 254)
                    self.assertEqual(len({(r["encoder"], r["quality"]) for r in shifted}), 6)
                    # Two VVenc settings produce a byte-identical payload.
                    unique = {(r["packet_sha256"], r["plane"]): r for r in shifted}
                    self.assertEqual((len(unique), total(unique.values(), "different")), (13, 26594))
                    self.assertEqual(len({packet for packet, _ in unique}), 5)
                else:
                    self.assertEqual(shifted, [])
        self.assertEqual(len({value[0] for value in reference.values()}), 8)
        preview = read("vvc-preview")
        self.assertEqual((len(preview), total(preview, "different")), (27, 34011))
        self.assertTrue(all(r["scalar"] == r["ffmpeg"] == "exact" for r in preview))
        trials = read("vvc-neon")
        self.assertEqual(len(trials), 86)
        controls = {r["mode"]: r["output_sha256"] for r in trials if r["scope"] == "control"}
        self.assertNotEqual(controls["all"], controls["only"])
        for row in trials:
            if row["scope"] == "control":
                continue
            triggers = row["selector"] in {
                "simde",
                "simde.IntraPrediction",
                "simde.IntraPrediction.IntraPredHorVerPdpc",
            }
            affected = triggers == (row["mode"] == "only")
            self.assertEqual(row["output_sha256"], controls["all" if affected else "only"])
            self.assertEqual(int(row["samples_changed"]), 34011 if affected else 0)

    def test_downstream_enum_patterns(self):
        rows = read("enums")
        self.assertEqual(len(rows), 145)
        self.assertTrue(all(r["candidate"] == "compiled" for r in rows))
        self.assertEqual(Counter(r["v020"] for r in rows), {"compiled": 141, "absent": 4})
        self.assertEqual(Counter(r["p214"] for r in rows), {"compiled": 141, "absent": 2, "E0004": 2})
        self.assertEqual(
            {r["path"] for r in rows if r["p214"] == "E0004"},
            {"heif_avif::IccIntent", "heif_heic::IccIntent"},
        )
        self.assertEqual(
            {r["path"] for r in rows if r["non_exhaustive"] == "1"},
            {"heif_avc::FieldOrder", "heif_jpeg::ColorModel"},
        )

    def test_candidate_packages(self):
        runs = read("workflows")
        purposes = {
            "ci",
            "linux",
            "arm-codecs",
            "linux-sdk",
            "desktop-sdk",
            "desktop-control",
            "android",
            "ios",
            "offline-sdk",
            "portable",
            "colour",
        }
        self.assertEqual({row["purpose"] for row in runs}, purposes)
        self.assertEqual(len({row["run_id"] for row in runs}), len(runs))
        self.assertEqual(len(runs), len(purposes))
        self.assertEqual({row["conclusion"] for row in runs}, {"success"})
        for row in runs:
            self.assertTrue((ROOT / row["workflow"]).is_file())
            self.assertLess(row["started_utc"], row["completed_utc"])
            self.assertGreater(int(row["attempt"]), 0)
        (revision,) = {row["revision"] for row in runs}
        self.assertRegex(revision, r"^[0-9a-f]{40}$")
        self.assertIn(revision, (HERE.parent / "upgrading-0.3.md").read_text())
        artifacts = read("artifacts")
        self.assertEqual(
            {r["run_id"] for r in artifacts}, {r["run_id"] for r in runs if r["purpose"] != "ci"}
        )
        owners = {run["run_id"]: run["purpose"] for run in runs}
        self.assertEqual(
            Counter(owners[r["run_id"]] for r in artifacts),
            {
                "linux": 7,
                "arm-codecs": 1,
                "linux-sdk": 4,
                "desktop-sdk": 2,
                "desktop-control": 2,
                "android": 1,
                "ios": 1,
                "offline-sdk": 5,
                "portable": 1,
                "colour": 8,
            },
        )
        self.assertEqual(len({r["id"] for r in artifacts}), len(artifacts))
        self.assertEqual(len({(r["run_id"], r["artifact"]) for r in artifacts}), len(artifacts))
        for row in artifacts:
            self.assertRegex(row["sha256"], r"^[0-9a-f]{64}$")
            self.assertGreater(int(row["bytes"]), 0)
            self.assertEqual(row["digest_source"], "checked")

        builds = read("sdks")
        targets = {
            ("linux", "aarch64"),
            ("linux", "x86_64"),
            ("macos", "arm64"),
            ("windows", "x86_64"),
            ("android", "aarch64"),
            ("android", "x86_64"),
            ("ios", "arm64"),
            ("ios-sim", "arm64"),
            ("ios-sim", "x86_64"),
        }
        expected = {(p, a, f) for p, a in targets for f in ("shared", "static")}
        expected.add(("macos", "arm64", "framework"))
        by_build = {(r["platform"], r["arch"], r["form"]): r for r in builds}
        self.assertEqual(len(builds), len(expected))
        self.assertEqual(by_build.keys(), expected)
        for row in builds:
            self.assertEqual(row["commit"], revision)
            self.assertEqual((row["functions"], row["objects"]), ("465", "1"))
            if row["platform"] in {"android", "ios", "ios-sim"}:
                self.assertEqual((row["link_codecs"], row["on_demand"]), ("none", "none"))
            if row["platform"] == "linux" and row["form"] == "shared":
                self.assertEqual(row["on_demand"], "libaom.so.3 libx265.so.199")

        control = read("sdk-control")
        self.assertEqual(len(control), 5)
        self.assertEqual(
            {(r["platform"], r["arch"], r["form"]) for r in control},
            {t for t in expected if t[0] in {"windows", "macos"}},
        )
        for row in control:
            primary = by_build[row["platform"], row["arch"], row["form"]]
            for name in ("commit", "functions", "objects", "link_codecs", "on_demand"):
                self.assertEqual(row[name], primary[name])
            self.assertRegex(row["sha256"], r"^[0-9a-f]{64}$")

        def linux(stem):
            rows = read(stem)
            self.assertEqual(len(rows), 2)
            self.assertEqual({r["arch"] for r in rows}, set(ARCHES))
            self.assertEqual({r["commit"] for r in rows}, {revision})
            return {r["arch"]: r for r in rows}

        replay = linux("sdk-linux")
        fixed = linux("default-sdk")
        offline = linux("offline")
        for arch in ARCHES:
            self.assertEqual(offline[arch]["stable_exports"], "466")
            self.assertEqual(replay[arch]["decoder_sha256"], fixed[arch]["decoder"])
            for form in ("shared", "static"):
                self.assertEqual(replay[arch][form + "_sha256"], by_build["linux", arch, form]["sha256"])

    def test_apple_target_records(self):
        indices = {
            (r["platform"], r["arch"], r["form"]): r["sha256"]
            for r in read("sdks")
            if r["platform"] in ("ios", "ios-sim")
        }
        self.assertEqual(len(indices), 6)
        for r in read("apple"):
            key = r["platform"], r["arch"], r["form"]
            self.assertEqual(indices.pop(key), r["sha256"])
            counts = [int(r[k]) for k in ("tagged_ios14", "legacy_ios10", "untagged_asm")]
            self.assertEqual(sum(counts), int(r["objects"]))
            if r["form"] == "shared":
                self.assertEqual(counts, [1, 0, 0])
            else:
                self.assertEqual(counts[-1], 66 if r["arch"] == "x86_64" else 0)
                self.assertEqual(int(r["objects"]), 768 if r["arch"] == "x86_64" else 695)
        self.assertFalse(indices)

    def test_mobile_execution_scope(self):
        rows = read("mobile")
        self.assertEqual(len(rows), 12)
        self.assertEqual(Counter(r["result"] for r in rows), {"ran": 6, "linked-only": 6})
        self.assertEqual(
            Counter(r["target"] for r in rows), {"device": 4, "emulator": 4, "simulator": 4}
        )
        self.assertEqual(
            {(r["version"], r["cancel"]) for r in rows if r["client"] == "Kotlin+JNI"},
            {("0.2.0", "adapter"), ("0.3.0", "signal")},
        )
        for row in rows:
            if row["target"] == "device" or (row["platform"], row["arch"]) == ("ios", "x86_64"):
                self.assertEqual(row["result"], "linked-only")
                self.assertFalse(row["cancel"] or row["foreground"] or row["large_grid"])
                continue
            self.assertEqual(row["result"], "ran")
            if row["client"].startswith("C/"):
                self.assertEqual(row["large_grid"], "100fa22a39ccee22")
                self.assertIn("tile-retry", row["cancel"])
            if "Swift" in row["client"] or "Kotlin" in row["client"]:
                self.assertEqual(row["foreground"], "displayed")
