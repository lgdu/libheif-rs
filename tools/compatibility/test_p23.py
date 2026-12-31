# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify P23 evidence independently of the short-lived CI downloads."""

from collections import Counter, defaultdict
import csv
from hashlib import sha256
from itertools import product
import unittest

from catalog import ROOT
from review import direct_calls, p22_audit, p23_audit


HERE = ROOT / "docs" / "p23"
ARCHES = ("aarch64", "x86_64")


def read(stem):
    with (HERE / f"{stem}.csv").open(newline="") as src:
        return list(csv.DictReader(src))


def digest(stem):
    return sha256((HERE / f"{stem}.csv").read_bytes()).hexdigest()


def counts(rows, *keys):
    return Counter(tuple(r[k] for k in keys) for r in rows)


def total(rows, key):
    return sum(int(r[key]) for r in rows)


class P23(unittest.TestCase):
    def test_scope(self):
        def key(r):
            return r["模块"], r["条目"]

        old = {key(r): r for r in p22_audit()}
        new = {key(r): r for r in p23_audit()}
        partial = {key(r): r for r in read("../compatibility/features") if r["实现状态"] == "部分实现"}
        self.assertEqual(len(new), 96)
        self.assertEqual(old.keys(), new.keys())
        self.assertEqual(partial.keys(), new.keys())
        self.assertEqual(
            Counter(r["批次"] for r in new.values()),
            {"P23.1": 2, "P23.2": 10, "P23.3": 9, "P23.4": 6, "P23.5": 69},
        )
        self.assertEqual(
            {r["条目"] for r in new.values() if "真机跳过" in r["复核方式"]},
            {
                "AVIF ISO 增益图封装",
                "AVIF ISO HDR 合成",
                "HDR 转 SDR",
                "WebCodecs",
                "进度与取消",
                "随附工具与集成",
            },
        )
        for k, r in new.items():
            self.assertNotEqual(r["本次核验范围"], old[k]["本次核验范围"])
            for field in ("本次核验范围", "剩余限制"):
                self.assertIn(r[field], partial[k]["Rust 对应或差距"])
            proofs = partial[k]["本仓库证据"].split()
            for p in r["对应报告或仓库路径"].split() + ["docs/p23/review.csv", "docs/p23.zh-CN.md"]:
                self.assertIn(p, proofs)
                self.assertTrue((ROOT / p).is_file(), p)

    def test_linux_pair(self):
        pinned = read("linux")
        current = read("p23-pair")
        self.assertEqual([{k: r[k] for k in pinned[0]} for r in current], pinned)
        self.assertEqual(len(current), 70)
        self.assertEqual(total(current, "rows_per_host"), 10252)
        optional = read("p233-pair")
        self.assertEqual((len(optional), total(optional, "rows_per_host")), (6, 451))
        for r in [*current, *optional]:
            panel = r["panel"]
            self.assertEqual(len(read(panel)), int(r["rows_per_host"]), panel)
            self.assertEqual(digest(panel), r["x86_64_sha256"], panel)
            arm = panel if r["x86_64_sha256"] == r["aarch64_sha256"] else panel + "-aarch64"
            self.assertEqual(digest(arm), r["aarch64_sha256"], arm)
        for name, column, tables, rows in (
            ("regression", "rows", 197, 26700),
            ("p22-pair", "rows_per_host", 11, 296),
            ("conversions", "rows", 24, 2632),
        ):
            data = read(name)
            self.assertEqual((len(data), total(data, column)), (tables, rows))
        self.assertEqual(read("public"), read("../p22/public"))
        for arch in ARCHES:
            data = read("conditional-" + arch)
            self.assertEqual({r["result"] for r in data}, {"ok"})
            self.assertEqual(len(data), 79)
            self.assertEqual(len(counts(data, "crate", "harness", "test")), 79)

    def test_cross_platform_exceptions(self):
        rows = read("platform-differences")
        self.assertEqual(len(rows), 73)
        self.assertEqual(len(counts(rows, "panel", "row_key", "field")), 73)
        self.assertEqual(len(counts(rows, "panel", "row_key")), 65)
        self.assertEqual(
            counts(rows, "panel"),
            {
                ("p234-pool",): 16,
                ("p235-camera",): 32,
                ("p235-display",): 4,
                ("p235-parallel-alpha",): 10,
                ("p235-pools",): 11,
            },
        )
        for row in rows:
            self.assertNotEqual(row["aarch64"], row["x86_64"])
        for suffix in ("", "-aarch64"):
            self.assertEqual(
                counts(read("p235-pools" + suffix), "baseline_tasks", "final_tasks"), {("1", "1"): 576}
            )
            for r in read("p235-display" + suffix):
                self.assertLess(float(r["source_max16"]), 0.04)
        self.assertEqual(sum(r["different_planes"] != "0" for r in read("vvc")), 10)

    def test_clients_and_stable_calls(self):
        calls = direct_calls("p23")
        self.assertEqual(calls, direct_calls("p219"))
        self.assertEqual(len(counts(calls, "arch", "symbol")), 930)
        expected = {r["test"] for r in read("capi-tests")}
        self.assertEqual(len(expected), 131)
        self.assertLessEqual({r["test"] for r in read("../p22/capi-tests")}, expected)
        for native in read("p13-native"):
            arch = native["arch"]
            by_arch = [r for r in calls if r["arch"] == arch]
            self.assertEqual(int(native["exports"]), len(by_arch) + 1)
            self.assertEqual(int(native["rust_tests"]), len(expected))
            panels = [r for r in read("public") if r["arch"] == arch]
            for key in ("exact", "both_rejected", "only_rust", "frames"):
                self.assertEqual(int(native[key]), total(panels, key))
            self.assertEqual(total(panels, "files"), 357)
            self.assertEqual(total(panels, "only_original"), 0)
        self.assertEqual(counts(read("p13-native"), "arch"), {(a,): 1 for a in ARCHES})

    def test_desktop_consumers(self):
        grouped = defaultdict(list)
        for row in read("desktop"):
            grouped[row["host"]].append(row)
            self.assertEqual(digest(row["panel"]), row["sha256"])
            self.assertEqual(len(read(row["panel"])), int(row["rows"]))
        self.assertEqual(
            set(grouped), {"linux-x86_64", "linux-aarch64", "macos-arm64", "windows-x86_64-gnu"}
        )
        for rows in grouped.values():
            self.assertEqual((len(rows), total(rows, "rows")), (7, 837))
        headers = read("p235-history")
        self.assertEqual(len(counts(headers, "headers")), 10)
        self.assertEqual(Counter(r["client"] for r in headers), {"C": 40, "C++": 20, "C++/options": 40})

    def test_rust_clients(self):
        types = read("records")
        enums = read("enums")
        self.assertEqual((len(types), len(enums)), (358, 152))
        self.assertEqual({r["candidate"] for r in types + enums}, {"compiled"})
        self.assertEqual(Counter(r["v020"] for r in enums), {"compiled": 141, "absent": 11})
        self.assertEqual(Counter(r["p214"] for r in enums), {"compiled": 141, "E0004": 2, "absent": 9})
        for key, count in [("v020", 329), ("p22", 339)]:
            self.assertEqual(sum(r[key] == "compiled" for r in types), count - 3)
            self.assertEqual(
                {r["path"]: r["added_field"] for r in types if r[key] == "E0027 E0063"},
                {
                    "heif_core::TiledLayout": "extra_dimensions",
                    "heif_core::jpeg2000::Codestream": "quality_layers",
                    "heif_j2k::Codestream": "quality_layers",
                },
            )

    def test_seeks_and_presentation(self):
        switch = read("p232-switch")
        self.assertEqual(total(switch, "seek_checks"), 576)
        for key in ("frames", "rust_c", "ffmpeg_times", "gst_times"):
            self.assertEqual(total(switch, key), 144)
        self.assertEqual(counts(switch, "libheif_status"), {("read 2/0",): 14, ("decode 7/0",): 4})
        for key, expected in [("ffmpeg_pixels", 112), ("gst_pixels", 120)]:
            self.assertEqual(total(switch, key), expected)
            self.assertEqual(total([r for r in switch if r["mode"] == "hev1"], key), 48)
        entries = read("p232-entry")
        for player, gap in [("gst", "next-frame"), ("ffmpeg", "gap-output")]:
            self.assertEqual(
                counts(entries, "expect", player),
                {("image", "match"): 103, ("image", "different-pixels"): 16, ("gap", gap): 8},
            )
        players = read("p232-players")
        keys = ["frames", "rust_c", "libheif_c", "ffmpeg_pts_pixels", "gst_pts_pixels"]
        self.assertEqual([total(players, key) for key in keys], [356, 356, 164, 332, 336])

    def test_fragment_ranges_and_retries(self):
        ranges = read("p232-ranges")
        self.assertEqual(total(ranges, "entries"), 288)
        self.assertEqual(total(ranges, "verified_lanes"), 864)
        self.assertEqual(total(ranges, "short_read_retries"), 8)
        for r in read("p232-paused"):
            self.assertEqual(int(r["window"]) + int(r["queue"]), int(r["budget"]))
            self.assertEqual(
                (r["paused_pushes"], r["short_read_retry"], r["cap_minus_one"]), ("64", "1", "1")
            )
        base = read("p232-base")
        self.assertEqual([total(base, k) for k in ("fragments", "packets", "restarted")], [10, 420, 333])
        physical = read("p232-physical")
        for r in physical:
            self.assertEqual(r["bytes_dts_pts_sync"], r["ffprobe"])
            # FFmpeg does not expose the fdsc track. Those packets are
            # independently checked against the original sample tables.
            if r["case"].startswith("bear-") or r["ffprobe"] == "0":
                self.assertEqual(r["direct_table"], r["packets"])
        self.assertEqual(total(physical, "missing"), 158)
        self.assertEqual(total(physical, "different"), 2)
        metadata = read("p232-metadata")
        self.assertEqual([total(metadata, k) for k in ("gpmd", "fdsc", "repacked")], [24, 1808, 24])

    def test_browser_lanes(self):
        surface = read("p232-surfaces")
        self.assertEqual(
            counts(surface, "actual", "backend"),
            {
                ("unsupported", "wasm"): 138,
                ("decoded", "webcodecs"): 45,
                ("decode", "wasm"): 24,
            },
        )
        self.assertEqual(max(int(r["max_delta"] or 0) for r in surface), 21)
        for r in surface:
            if r["backend"] == "wasm":
                self.assertEqual(r["preferred_sha256"], r["reference_rgba_sha256"])
        web = read("p232-web")
        self.assertEqual(
            [total(web, k) for k in ("native_frames", "software_frames", "fragment_frames")],
            [96, 288, 288],
        )
        self.assertEqual(max(int(r["native_max_delta"] or 0) for r in web), 43)
        sessions = read("p232-lifetime")
        self.assertEqual(total(sessions, "left_frames") + total(sessions, "right_frames"), 108)
        self.assertEqual(total(sessions, "listeners"), 0)
        hosted = read("p232-lifetime-hosted")
        self.assertEqual(len(hosted), 12)
        self.assertEqual(len(sessions), len(hosted))
        for original, replay in zip(sessions, hosted, strict=True):
            for r in (original, replay):
                self.assertEqual(r["profile"] == "chromium", r["forced_gc"] == "1")
                for created, freed in (("memories", "freed_memories"), ("output_views", "freed_views")):
                    n = int(r.pop(freed))
                    self.assertGreaterEqual(n, 0)
                    self.assertLessEqual(n, int(r[created]))
                    # A passive collection is not a release guarantee.
                    if r["forced_gc"] == "1":
                        self.assertEqual(n, int(r[created]))
            self.assertEqual(original, replay)
        for panel in ("web-routing", "p223-canvas"):
            self.assertEqual(read(panel), read("../p22/" + panel))

    def test_optional_images(self):
        fields = read("p233-fields")
        self.assertEqual(
            [total(fields, k) for k in ("frames", "samples", "loop_exact", "seeks_exact")],
            [826, 1153, 2306, 474],
        )
        self.assertEqual(
            counts(fields, "entry", "libheif_stop"),
            {("avc1", "end"): 12, ("avc1", "decode 7/0"): 12, ("avc3", "read 2/0"): 10},
        )
        palette = read("p233-palette")
        self.assertEqual(
            [total(palette, k) for k in ("index_signed", "index_equal", "plane_equal")],
            [18, 15840, 63360],
        )
        self.assertEqual(counts(read("p233-levels"), "openjph"), {("exact",): 84})
        layers = read("p233-layers")
        self.assertEqual(counts(layers, "openjpeg"), {("exact",): 252})
        self.assertEqual(counts(layers, "single_layer")[("preview",)], 63)
        self.assertEqual(counts(layers, "libheif"), {("",): 231, ("exact",): 17, ("decode 7/0",): 4})
        for r in read("p233-coverage"):
            self.assertEqual(int(r["channels_equal"]), 4 * int(r["visible_pixels"]))
            self.assertEqual(r["default"], "unspecified CMYK polarity")
        for name in ("p233-ink", "p233-ink-aarch64"):
            rows = [r for r in read(name) if r["policy"] == "ok"]
            self.assertEqual(len(rows), 25)
            self.assertEqual(max(int(r["max_delta"]) for r in rows), 1)

    def test_white_point_and_camera(self):
        lcms, apple = (read("p233-white-" + name) for name in ("lcms", "macos"))
        keys = ("profile", "sha256", "intent", "mode", "pixels", "white_rust")
        self.assertEqual(counts(lcms, *keys), counts(apple, *keys))
        self.assertEqual(len(lcms), 152)
        self.assertEqual(max(int(r["max_code16"]) for r in lcms), 1)
        self.assertEqual(max(int(r["max_code16"]) for r in apple if r["profile"] == "D1"), 15074)
        self.assertEqual(read("photos"), read("../p22/photos"))
        self.assertEqual(read("highlights"), read("../p22/highlights"))
        for workers in ("1", "4"):
            rotations = [r for r in read("p233-orientation") if r["workers"] == workers]
            for key in ("photos", "rgb_exact", "y8_exact", "modes_equal"):
                self.assertEqual(total(rotations, key), 11)
            self.assertEqual(total(rotations, "rgb_pixels"), 153634368)
            self.assertEqual(total(rotations, "hdr16_values"), 460903104)
            self.assertEqual(max(int(r["max_delta"]) for r in rotations), 1)

    def test_plugin_accounting(self):
        for r in read("p234-canvases"):
            self.assertEqual((r["below"], r["exact"]), ("0", "1"))
        for r in read("p234-pool"):
            # v5 plugins do not report every internal allocation.
            expected = "6/1000" if r["api"] == "6" and r["one_byte_short"] == "1" else "0/0"
            self.assertEqual(r["result"], expected)
            self.assertEqual(r["next_y"], "32")
            self.assertGreaterEqual(int(r["after_hwm_kib"]), int(r["before_hwm_kib"]))
        self.assertEqual(
            counts(read("p234-retries"), "reader", "complete"),
            {("rust", "1"): 36, ("upstream", "0"): 30, ("upstream", "1"): 6},
        )
        self.assertEqual(
            counts(read("p234-pause"), "reader", "exact"),
            {("rust", "1"): 84, ("upstream", "0"): 60, ("upstream", "1"): 24},
        )
        for enabled in ("0", "1"):
            for r in read("p235-reload-rust-" + enabled):
                self.assertEqual((r["init"], r["cleanup"], r["still_loaded"]), ("1", "1", "0"))
                self.assertEqual(r["created"], r["destroyed"])

    def test_vvc_builds(self):
        summary = read("vvc")
        self.assertEqual(len(summary), 96)
        reference = {}
        for arch, compiler in product(ARCHES, ("gcc", "clang")):
            host = arch + "-" + compiler
            planes = read("vvc-" + host)
            self.assertEqual(len(planes), 648)
            groups = defaultdict(list)
            for r in planes:
                key = r["encoder"], r["quality"], r["plane"]
                pair = r["packet_sha256"], r["ffmpeg_sha256"]
                self.assertEqual(reference.setdefault(key, pair), pair)
                self.assertEqual(r["direct_sha256"] == r["ffmpeg_sha256"], r["different"] == "0")
                groups[r["version"], r["flags"], r["dispatch"]].append(r)
            for s in summary:
                if s["host"] != host:
                    continue
                rows = groups.pop((s["version"], s["flags"], s["dispatch"]))
                self.assertEqual(len(rows), 27)
                changed = [r for r in rows if r["different"] != "0"]
                self.assertEqual(total(changed, "different"), int(s["samples"]))
                self.assertEqual(len(changed), int(s["different_planes"]))
                expected = (
                    host == "aarch64-gcc" and s["flags"] == "-O2 -DNDEBUG" and s["dispatch"] != "scalar"
                )
                self.assertEqual(
                    (s["different_settings"], s["different_packets"], len(changed)),
                    ("6", "5", 16) if expected else ("0", "0", 0),
                )
            self.assertFalse(groups)
        self.assertEqual(len({p for p, _ in reference.values()}), 8)

    def test_color_rounding(self):
        rows = read("p235-rounding-summary")
        self.assertEqual(len(rows), 32)
        for arch, sharp, mode in product(ARCHES, ("OFF", "ON"), ("separate", "native")):
            group = [r for r in rows if (r["arch"], r["sharp"], r["rounding"]) == (arch, sharp, mode)]
            self.assertEqual(
                [total(group, k) for k in ("cases", "checked", "unwritten", "tail", "tail_differences")],
                [84, 38688, 96, 864, 0],
            )
            fused = arch == "aarch64" and mode == "native"
            self.assertEqual(total(group, "differences"), 220 if fused else 0)
            self.assertEqual(max(int(r["max_delta"]) for r in group), 17 if fused else 0)
            if (arch, sharp, mode) == ("x86_64", "OFF", "separate"):
                self.assertEqual({r["sha256"] for r in group}, {digest("p235-rounding")})

    def test_read_and_write_cases(self):
        for panel, n, exact in [("compact", 776, 776), ("windows", 128, 128), ("volume", 144, 128)]:
            rows = read("p235-" + panel)
            self.assertEqual((len(rows), total(rows, "same")), (n, exact))
            for row in rows:
                self.assertEqual(row["same"] == "1", row["upstream"] == row["rust"])
        rows = read("p235-branded")
        self.assertEqual(counts(rows, "both_c"), {("0/0",): 42, ("2/118",): 18})
        self.assertEqual(
            counts(rows, "libavif"), {("exact",): 26, ("depth",): 12, ("alignment",): 5, ("short",): 17}
        )
        camera = read("p235-camera")
        self.assertEqual(
            counts(camera, "rays", "axes"), {("4096", "q30"): 32, ("4096", "unsupported"): 16}
        )
        for r in camera:
            self.assertLessEqual(0, float(r["retained_max_px"]))
            self.assertLess(float(r["retained_max_px"]), 1e-10)
            if r["axes"] == "q30":
                self.assertLessEqual(0, float(r["axes_max_px"]))
                self.assertLess(float(r["axes_max_px"]), 1e-6)

    def test_reconstructions(self):
        rows = read("p235-quality")
        self.assertEqual(len(rows), 2160)
        cases = defaultdict(list)
        changed = defaultdict(set)
        for r in rows:
            key = tuple(r[k] for k in ("width", "height", "pattern", "depth", "q"))
            cases[key].append(r)
            if int(r["changed"]):
                changed[r["decoder"]].add(key)
            self.assertEqual(int(r["changed"]) == 0, int(r["max_abs"]) == 0)
        self.assertEqual(len(cases), 120)
        for group in cases.values():
            self.assertEqual(len({r["annexb_sha256"] for r in group}), 1)
            self.assertEqual(len(counts(group, "decoder", "channel")), 18)
            self.assertEqual(counts(group, "channel"), {(p,): 6 for p in "YUV"})
        self.assertEqual(len(changed["rs-vs-x265"]), 0)
        self.assertEqual(len(changed["ffmpeg-vs-x265"]), 30)
        self.assertEqual(len(changed["libde265-rs"]), 42)
        self.assertEqual(changed["rs-vs-ffmpeg"], changed["ffmpeg-vs-x265"])
        (x265,) = {r["decoder"] for r in rows if r["decoder"].startswith("x265-")}
        self.assertEqual(changed[x265], changed["libde265-rs"])

    def test_linux_sdk_outputs(self):
        wide = read("sdk-wide")
        self.assertEqual(
            counts(wide, "format"), {(key,): 29 for key in ("native", "rgba-le", "rgba-be")}
        )
        self.assertEqual({r["bits"] for r in wide}, {"10", "12"})
        raw = read("sdk-rust")
        self.assertEqual(counts(raw, "stage"), {("ok",): 351, ("read",): 4, ("decode",): 2})
        public = read("../c-read")
        self.assertEqual(len(public), len(raw))
        for a, b in zip(public, raw, strict=True):
            for field in b:
                key = field if field in ("set", "source", "path", "input") else "rust_" + field
                self.assertEqual(a[key], b[field])
        self.assertEqual(
            counts(read("sdk-static"), "codec", "writer", "timing_metadata"),
            {(key, "static", "exact"): 4 for key in ("HEIC", "AVIF")},
        )
        for r in read("sdk-static"):
            self.assertEqual(r["frames"], r["equal_pixels"])
        for sdk in read("sdk-linux"):
            for key, file in (
                ("public", "sdk-rust"),
                ("wide", "sdk-wide"),
                ("frames", "../c-sequences-public"),
                ("static_sequences", "sdk-static"),
            ):
                self.assertEqual(sdk[key + "_sha256"], digest(file))

    def test_rebuilt_sdks(self):
        runs = read("workflows")
        self.assertEqual(len(runs), 11)
        self.assertEqual({r["conclusion"] for r in runs}, {"success"})
        (revision,) = {r["revision"] for r in runs}
        self.assertRegex(revision, r"^[a-f0-9]{40}$")
        self.assertIn(revision, (HERE.parent / "upgrading-0.3.md").read_text())
        owners = {r["run_id"]: r["purpose"] for r in runs}
        self.assertEqual(len(owners), len(runs))
        archives = read("artifacts")
        self.assertEqual(
            Counter(owners[r["run_id"]] for r in archives),
            {
                "linux": 8,
                "arm-codecs": 6,
                "linux-sdk": 4,
                "desktop-sdk": 2,
                "desktop-control": 2,
                "offline-sdk": 5,
                "colour": 8,
                "android": 1,
                "ios": 1,
                "portable": 1,
            },
        )
        self.assertEqual(len(counts(archives, "run_id", "artifact")), len(archives))
        for r in archives:
            self.assertRegex(r["sha256"], r"^[a-f0-9]{64}$")
            self.assertEqual(r["digest_source"], "checked")
            self.assertGreater(int(r["bytes"]), 0)

        def builds(name):
            records = read(name)
            self.assertEqual({r["commit"] for r in records}, {revision})
            self.assertEqual(counts(records, "functions", "objects"), {("465", "1"): len(records)})
            self.assertEqual(len(counts(records, "platform", "arch", "form")), len(records))
            return {(r["platform"], r["arch"], r["form"]): r for r in records}

        kits = builds("sdks")
        self.assertEqual(len(kits), 19)
        self.assertEqual(len({r["package_sha256"] for r in kits.values()}), 7)
        self.assertEqual(Counter(k[2] for k in kits), {"static": 9, "shared": 9, "framework": 1})
        for key, r in kits.items():
            if key[0] in ("android", "ios", "ios-sim"):
                self.assertEqual((r["link_codecs"], r["on_demand"]), ("none", "none"))
        controls = builds("sdk-control")
        self.assertEqual(set(controls), {k for k in kits if k[0] in ("macos", "windows")})
        for key, r in controls.items():
            for k in ("link_codecs", "on_demand"):
                self.assertEqual(r[k], kits[key][k])
        again = {(r["host"], r["panel"]): r["sha256"] for r in read("desktop-control")}
        self.assertEqual(len(again), 24)
        for r in read("desktop"):
            if not r["host"].startswith("linux-"):
                self.assertEqual(again[r["host"], r["panel"]], r["sha256"])

        def linux(stem):
            records = read(stem)
            self.assertEqual({r["commit"] for r in records}, {revision})
            self.assertEqual(counts(records, "arch"), {(a,): 1 for a in ARCHES})
            return {r["arch"]: r for r in records}

        consumers, fixed, offline = map(linux, ("sdk-linux", "default-sdk", "offline"))
        for arch in ARCHES:
            self.assertEqual(offline[arch]["stable_exports"], "466")
            self.assertEqual(consumers[arch]["decoder_sha256"], fixed[arch]["decoder"])
            for form in ("shared", "static"):
                self.assertEqual(consumers[arch][form + "_sha256"], kits["linux", arch, form]["sha256"])
        apple = read("apple")
        self.assertEqual(len(apple), 6)
        for r in apple:
            self.assertEqual(r["sha256"], kits[r["platform"], r["arch"], r["form"]]["sha256"])
            self.assertEqual(
                int(r["objects"]),
                sum(int(r[k]) for k in ("tagged_ios14", "legacy_ios10", "untagged_asm")),
            )
            self.assertEqual(r["untagged_asm"], "0")

    def test_simulators_and_hardware(self):
        rows = read("mobile")
        self.assertEqual(
            counts(rows, "target", "result"),
            {
                ("emulator", "ran"): 4,
                ("simulator", "ran"): 2,
                ("simulator", "linked-only"): 2,
                ("device", "linked-only"): 4,
            },
        )
        self.assertEqual(
            {(r["version"], r["cancel"]) for r in rows if r["client"] == "Kotlin+JNI"},
            {("0.2.0", "adapter"), ("0.3.0", "signal")},
        )
        for r in rows:
            if r["target"] == "device" or (r["platform"], r["arch"]) == ("ios", "x86_64"):
                self.assertEqual(r["result"], "linked-only")
                self.assertFalse(
                    r["large_grid"]
                    or r["cancel"]
                    or r["foreground"]
                    or r["cold_restart"]
                    or r["pressure"]
                )
                continue
            self.assertEqual(r["large_grid"], "100fa22a39ccee22")
            if "Swift" in r["client"] or "Kotlin" in r["client"]:
                self.assertEqual(r["cold_restart"], r["large_grid"])
                self.assertEqual(r["foreground"], "displayed")
                self.assertEqual(
                    r["pressure"],
                    "background-trim" if r["platform"] == "android" else "injected-delegate",
                )
