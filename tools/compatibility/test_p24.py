# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recompute P24 findings from the published observations, without CI downloads.

Only the historic starting inventory is frozen here. A new feature verdict
does not require editing tests for this round of observations.
"""
from collections import Counter
import csv
from hashlib import sha256
from itertools import product
import json
import subprocess
import sys
import unittest

from catalog import ROOT

HERE = ROOT / "docs/p24"
ARCHES = ("aarch64", "x86_64")
DESKTOP = ("linux-aarch64", "linux-x86_64", "macos-arm64", "windows-gnu", "windows-msvc")


def read(stem):
    with (HERE / f"{stem}.csv").open(newline="", encoding="utf-8") as f:
        return list(csv.DictReader(f))


def digest(stem):
    return sha256((HERE / f"{stem}.csv").read_bytes()).hexdigest()


def counts(table, key):
    return Counter(row[key] for row in table)


def total(table, key):
    return sum(int(row[key]) for row in table)


class P24Evidence(unittest.TestCase):
    def table(self, stem, size, fields):
        rows = read(stem)
        self.assertEqual(size, len(rows), stem)
        self.assertEqual(size, len({tuple(r[k] for k in fields.split()) for r in rows}), stem)
        return rows

    def test_starting_verdicts_not_current_status(self):
        start = self.table("baseline", 145, "编号")
        self.assertEqual(digest("baseline"), "79751f841ddd0fe46db4f9cccbe0ae9758247abd615eb9dcbeed4d22eded3cc6")
        self.assertEqual([r["编号"] for r in start if r["实现状态"] == "部分实现"],
                         "F020 F021 F088 F120 F121 F125 F132 F144".split())
        active = {r["编号"]: r for r in self.table("../feature-audit", 145, "编号")}
        for old in start:
            row = active[old["编号"]]
            self.assertEqual(row["条目"], old["条目"])
            for key in ("实现", "验证"):
                self.assertEqual(row["P24.0 " + key], old[key + "状态"])

    def test_linux_reports(self):
        panels = self.table("p24-pair", 30, "panel")
        self.assertEqual(total(panels, "rows_per_host"), 4717)
        replay = [r for r in panels if r["panel"].startswith(("p222-", "p235-"))]
        self.assertEqual(total(replay, "rows_per_host"), 658)
        for row in panels:
            panel = row["panel"]
            for arch in ARCHES:
                if row in replay:
                    # P22/23 apply per-field exceptions to these separate opted-in runs.
                    self.assertRegex(row[arch + "_sha256"], "^[0-9a-f]{64}$")
                    continue
                name = f"{panel}-{arch}" if panel.endswith("-linux") else panel
                self.assertEqual(len(read(name)), int(row["rows_per_host"]))
                self.assertEqual(digest(name), row[arch + "_sha256"], (arch, panel))

    def test_original_and_edited_public_inputs(self):
        rows = self.table("p24-public-write", 357, "codec source path")
        strict = "0/0 4/0 0 4/0 4/0 4/0 0"
        success = "0/0 9/5000 1 0/0 9/5000 0/0 1"
        edited = [r for r in rows if r["brand_sha256"]]
        self.assertEqual(counts(edited, "codec"), {"HEIC": 103, "AVIF": 250})
        self.assertEqual(sum(r["original"] == strict for r in rows), 354)
        self.assertEqual(sum(r["rust"] == strict for r in rows), 353)
        self.assertEqual(counts(edited, "dinf"), {"1": 22, "0": 331})
        self.assertEqual(counts(edited, "grpl"), {"1": 19, "0": 334})
        self.assertEqual(sum(r["dinf"] == r["grpl"] == "1" for r in edited), 1)
        for r, expected in zip(rows, read("../c-read"), strict=True):
            self.assertEqual((r["codec"], r["source"], r["path"]),
                             (expected["set"], expected["source"], expected["path"]))
            self.assertRegex(r["input_sha256"], "^[a-f0-9]{64}$")
            self.assertEqual(r["copy"], r["brand"])
            for side in ("original", "rust"):
                stage, code, subcode, pixels = (expected[side + "_" + field]
                                                for field in ("stage", "error", "suberror", "sha256"))
                self.assertEqual(r[side], f"{code}/{subcode}" if stage == "read" else strict)
                reopen = pixels or f"{stage}/{code}/{subcode}"
                self.assertEqual(r[side + "_reopen"], reopen if r["rust"] == strict else "")
            if r["rust"] == strict:
                self.assertEqual(r["copy"], success)
                self.assertEqual(r["input_sha256"], r["copy_sha256"])
                self.assertRegex(r["brand_sha256"], "^[a-f0-9]{64}$")
                self.assertNotEqual(r["brand_sha256"], r["copy_sha256"])
            else:
                self.assertEqual(r["copy"], r["rust"])
                self.assertFalse(any(r[k] for k in ("dinf", "grpl", "copy_sha256", "brand_sha256")))

    def test_reopen_and_retry(self):
        def summaries(stem):
            rows = self.table(stem, 192, "codec case input action")
            self.assertEqual(counts(rows, "codec"), {"heic": 96, "avif": 96})
            self.assertEqual(counts(rows, "tracks"), {"0": 152, "1": 24, "5": 16})
            self.assertEqual(sum(r["rust"].endswith("9/5000 1 0/0 9/5000 0/0 1") for r in rows), 160)
            for r in rows:
                if r["rust"].endswith(" 0"):
                    _, err, calls, retry, short, callback, accepted = r["rust"].split()
                    self.assertIn(err, ("6/1000", "2/0", "2/100"))
                    self.assertEqual([retry, short, callback], [err] * 3)
                    self.assertEqual((calls, accepted), ("0", "0"))
                if r["tracks"] == "5":
                    self.assertEqual(r["samples"], "6")
            return {(r["codec"], r["case"], r["input"], r["action"]):
                    (r["rust"], r["tracks"], r["samples"], r["decoded_planes"]) for r in rows}

        self.assertEqual(summaries("p24-write"), summaries("p24-deflate"))

    def test_joint_layers_and_independent_planes(self):
        layers = self.table("p24-joint", 48, "config point frame threads")
        self.assertEqual(counts(layers, "dav1d"), {"exact": 48})
        self.assertEqual({(r["spatial"], r["temporal"]) for r in layers}, set(product("01", repeat=2)))
        self.assertEqual(counts(layers, "threads"), {"1": 24, "4": 24})
        previews = self.table("p24-joint-preview", 24, "config point strict cap")
        for r in previews:
            status = "4/0" if r["strict"] == "1" else "6/1000" if r["cap"] == "7" else "0/0"
            self.assertEqual(r["rust"], status)
            self.assertEqual(r["rust_pixels"], "exact" if status == "0/0" else "-")
        samples = self.table("p24-separate", 18, "depth crop nal_length")
        self.assertEqual(counts(samples, "depth"), {"8": 6, "10": 6, "12": 6})
        self.assertEqual(counts(samples, "upstream_decode"), {"0/0": 6, "2/0": 12})
        for r in samples:
            self.assertEqual((r["upstream_read"], r["rust_read"]), ("0/0", "0/0"))
            self.assertEqual((r["rust_decode"], r["rust_planes"]), ("4/0", "-"))
            self.assertNotEqual(r["upstream_planes"], "111")

    def test_ordinary_heic444_matches_the_same_reconstructions(self):
        # Bind the two native runs to the per-plane observations, then match
        # the *same payloads* in the decoder-only test. No separate planes.
        base = "../p23/p235-quality"
        pair, = [r for r in read("p23-pair") if r["panel"] == "p235-quality"]
        for arch in ARCHES:
            self.assertEqual(pair[arch + "_sha256"], digest(base))
        columns = "width height pattern depth q"
        samples = self.table(base, 2160, columns + " decoder channel")
        controls = self.table("../feature-evidence/heic444-qp", 120, columns)

        def key(r):
            return tuple(r[c] for c in columns.split())

        decoded = {(key(r), r["decoder"], r["channel"]): r for r in samples}
        encoder, = {r["decoder"] for r in samples if r["decoder"].startswith("x265-")}
        changed = [r for r in controls if int(r["C_diff"])]
        self.assertEqual(counts(changed, "depth"), {"8": 14, "10": 14, "12": 14})
        self.assertEqual([len({r["annexb_sha256"] for r in rows}) for rows in (controls, changed)], [72, 27])
        for r in controls:
            high = max(int(r[c]) for c in ("max_qPiCb", "max_qPiCr")) > 51
            self.assertEqual(int(r["C_diff"]), high)
            self.assertEqual(r["C_sha256"], r["logged_sha256"])
            self.assertEqual(r["C_sha256"] != r["x265_sha256"], high)
            self.assertEqual(r["qp51_sha256"], r["x265_sha256"])
            self.assertEqual(r["RS_sha256"], r["x265_sha256"])
            self.assertEqual(r["diff_Y"], "0")
            for plane in "YUV":
                original = decoded[key(r), encoder, plane]
                rust = decoded[key(r), "rs-vs-x265", plane]
                self.assertEqual(original["annexb_sha256"], r["annexb_sha256"])
                self.assertEqual(rust["annexb_sha256"], r["annexb_sha256"])
                self.assertEqual(original["changed"], r["diff_" + plane])
                self.assertEqual(rust["changed"], "0")

    def test_fields_and_vui(self):
        avc = self.table("p24-x264", 64, "mode settings")
        self.assertEqual(counts(avc, "vcl_equal"), {"true": 52, "": 12})
        for row in avc:
            self.assertEqual(row["reference"], row["rust"])
            self.assertEqual(row["vcl_equal"] == "true", row["rust"] == "ok")
        for row in self.table("p24-x264-timing", 4, "mode host"):
            reverse = row["host"] == "upstream" and row["mode"] == "automatic"
            self.assertEqual((row["num_units_in_tick"], row["time_scale"]),
                             ("25", "2") if reverse else ("1", "50"))
        fields = self.table("p24-fields", 34, "file storage entry")
        self.assertEqual(counts(fields, "status"), {"read 2/0": 22, "decode 7/0": 12})
        self.assertEqual([total(fields, k) for k in ("samples", "seeks", "rejected", "ffmpeg_frames", "woven")],
                         [2960, 476, 654, 1652, 510])
        self.assertEqual(len({(r["file"], r["sha256"]) for r in fields}), 17)

    def test_unequal_gops_and_rate_control(self):
        cases = self.table("p24-open", 32, "ctts cra clock split")
        for r in cases:
            self.assertEqual([int(r[f]) for f in ("sequential", "seeks", "resumed", "table_exact")],
                             [14, 28, 13, 28])
            self.assertEqual([int(r[f]) for f in ("rust_color", "rust_alpha", "rust_duration", "rust_tail")],
                             [14, 14, 14, 1])
            signed_fragment = r["ctts"] == "1" and r["split"] != "flat"
            shift = (85, 42) if r["clock"] == "variable" else (80, 40)
            if r["cra"] == "alpha":
                shift = shift[::-1]
            self.assertEqual((int(r["ffmpeg_initial_ms"]), int(r["ffmpeg_alpha_initial_ms"])),
                             shift if signed_fragment else (0, 0))
        self.assertEqual([total(cases, f) for f in ("ffmpeg_pts_pixels", "ffmpeg_alpha_pts_pixels",
                                                   "gst_pts_pixels", "upstream_frames")], [280, 280, 426, 108])
        alpha = self.table("p24-movie-alpha", 84, "codec case frame plane")
        self.assertEqual(Counter((r["codec"], r["same"]) for r in alpha),
                         {("avif", "1"): 60, ("heic", "1"): 12, ("heic", "0"): 12})
        for r in alpha:
            self.assertEqual(r["rate_control_match"], "1")
            self.assertEqual(r["original_lossless"], r["rust_lossless"])
            self.assertEqual(r["same"] == "1", r["original_sha256"] == r["rust_sha256"])
            if r["same"] == "0":
                self.assertEqual((r["original_vui"], r["rust_vui"], r["control_vui"]),
                                 ("40/1000", "1000/40", "1000/40"))
                self.assertNotEqual(r["frame"], "0")

    def test_encoder_version_controls(self):
        controls = self.table("encoder-builds", 8, "panel key")
        self.assertEqual(Counter((r["backend"], r["hosted_version"], r["local_version"]) for r in controls),
                         {("x265", "3.5", "4.1"): 4, ("libaom", "3.8.2", "3.12.1"): 4})
        changed = {(r["panel"], r["key"]): r["current"] for r in read("sequence-changes")}
        alpha = {"/".join(r[f] for f in ("codec", "case", "frame", "plane")): r for r in read("p24-movie-alpha")}
        for r in controls:
            self.assertEqual(r["hosted"], r["control"])
            self.assertNotEqual(r["local"], r["control"])
            if r["backend"] == "x265":
                self.assertEqual(r["hosted"], changed[r["panel"], r["key"]])
            else:
                self.assertEqual(r["panel"], "p24-movie-alpha.csv")
                self.assertEqual(r["hosted"], alpha[r["key"]]["original_sha256"])
                self.assertEqual(r["hosted"], alpha[r["key"]]["rust_sha256"])

    def test_slices_packed_and_shared_storage(self):
        slices = self.table("p24-slices", 60, "codec axes alpha slice")
        self.assertEqual(counts(slices, "axes"), {"0": 4, "1": 8, "2": 24, "8": 24})
        self.assertEqual(counts(slices, "original_access"), {"xy": 16, "directory-swap": 44})
        for r in slices:
            self.assertEqual((r["tiles"], r["original"], r["rust"]), ("2", "exact", "exact"))
        layouts = self.table("p24-packed", 78, "layout storage version")
        self.assertEqual(len(counts(layouts, "layout")), 14)
        self.assertEqual(counts(layouts, "rust"), {"exact": 78})
        self.assertEqual(counts(layouts, "ffmpeg"), {"exact": 12, "": 66})
        self.assertEqual(counts(layouts, "upstream"), {"exact": 5, "4/3002": 65, "4/3001": 8})
        storage = self.table("p24-storage", 136, "writer encoder chroma bits enabled reader")
        self.assertEqual(counts(storage, "pixels"), {"exact": 132, "4/3002": 4})
        self.assertTrue(all(r["reader"] == "upstream" for r in storage if r["pixels"] != "exact"))

    def test_vvc_same_backend_and_fixed_payload(self):
        switches = self.table("p24-vvc-switch", 4, "decoder middle_encoder")
        self.assertTrue(all((r["frames"], r["comparison"]) == ("24", "exact") for r in switches))
        framing = self.table("p24-vvc-framing", 20, "kind prefix_or_case decoder")
        self.assertEqual(counts(framing, "plane_check"), {"exact": 12, "rejected": 8})
        self.assertEqual(counts(framing, "original"), {"skip": 8, "2/0": 8, "0/0": 4})
        inputs = {}
        for host in (*ARCHES, "replay"):
            streams = self.table(f"p24-vvc-inputs-{host}", 20, "case")
            table = inputs[host] = {r["case"]: r for r in streams}
            keys = "encoder kind chroma depth writer decoder threads"
            for r in self.table("p24-vvc-" + host, 80, keys):
                name = "-".join(r[k] for k in keys.split()[:5]) + ".heif"
                self.assertEqual(r["rust"], "exact")
                self.assertEqual(r["sha256"], table[name][r["decoder"]])
        summary = self.table("vvc-replay", 20, "case")
        for r in summary:
            arm, local, replay = [inputs[a][r["case"]] for a in (*ARCHES, "replay")]
            self.assertEqual(r["same_encoding"] == "1", local["file_sha256"] == arm["file_sha256"])
            self.assertEqual(arm["file_sha256"], replay["file_sha256"])
            self.assertEqual(arm["no_alias"], replay["vvdec"])
            self.assertEqual(replay["vvdec"], replay["ffmpeg"])
            self.assertEqual(replay["ffmpeg"], arm["ffmpeg"])
            self.assertEqual(arm["vvdec"] == replay["vvdec"], r["replay_vvdec"] == "1")
        self.assertEqual((total(summary, "same_encoding"), total(summary, "replay_vvdec")), (18, 6))

    def test_lossless_and_grid_preflight(self):
        for backend, size, accepted in (("", 288, 288), ("-alt", 224, 26), ("-svt4", 224, 32)):
            rows = self.table("p24-lossless" + backend, size, "encoder mask format alpha switches")
            self.assertEqual(counts(rows, "status")["accepted"], accepted)
            for r in rows:
                if r["status"] == "accepted":
                    self.assertEqual(r["c_readers"], "exact")
                    for component, bit in (("color", 1), ("alpha_plane", 2)):
                        if int(r["switches"]) & bit:
                            self.assertRegex(r[component], "^[0-9a-f]{64}$")
                        else:
                            self.assertEqual(r[component], "lossy")
                else:
                    self.assertEqual((r["status"], r["color"], r["alpha_plane"]), ("rejected", "", ""))
        raw = self.table("p24-reversible", 72, "encoder format x y")
        self.assertEqual(counts(raw, "rust"), {"exact": 72})
        jph = [r for r in raw if r["encoder"] == "OpenJPH"]
        for independent in ("independent_openjph", "independent_openjpeg"):
            self.assertEqual(counts(jph, independent), {"exact": 48})
        grids = self.table("p24-grid", 240, "writer mode width height bits alpha sub420 brand")
        self.assertEqual(counts(grids, "preflight")["exact"], 78)
        self.assertTrue(all((r["preflight"] == "exact") == (r["libavif"] == "exact") for r in grids))

    def test_rounding_and_coordinate_frames(self):
        rows = self.table("p24-precision", 8 * 294, "arch native sharp width height pattern bits route plane")
        for arch, native, sharp in product(ARCHES, "01", "01"):
            part = [r for r in rows if (r["arch"], r["native"], r["sharp"]) == (arch, native, sharp)]
            self.assertEqual([len(part), total(part, "checked"), total(part, "unwritten")], [294, 70944, 96])
            self.assertEqual(total(part, "different"), 220 if (arch, native) == ("aarch64", "1") else 0)
        regions = self.table("p24-regions", 228, "codec writer mask_kind mask_bits mode")
        for field in ("raw_geometry", "mask_samples", "pixel_map"):
            self.assertEqual(counts(regions, field), {"exact": 228})
        self.assertEqual(counts(regions, "default_vs_libheif"), {"same": 120, "quarter-turn": 108})
        sensor = self.table("p24-sensor", 192, "compression x y order turn mirror")
        self.assertEqual(counts(sensor, "rewritten_readers"), {"2": 192})

    def test_browser_and_node(self):
        engines = ("chromium", "firefox", "node-wasm")
        wasm = self.table("p24-browser", 72, "engine build sample id")
        native = self.table("p24-node", 16, "engine build sample id")
        self.assertEqual(Counter((r["engine"], r["build"]) for r in wasm),
                         dict.fromkeys(product(engines, ("original", "rust", "full")), 8))
        self.assertEqual(counts(wasm, "av1"), {"11/6003": 72})
        self.assertEqual(counts(native, "av1"), {"native": 16})
        samples = {}
        for r in native + wasm:
            self.assertEqual((r["version"], r["entries"], r["releases"]), ("1.23.7", "203", "17"))
            image = (r["sample"], r["id"])
            fast = r["engine"] != "node-api" and r["build"] != "full"
            pixels = (r["yuv"], r["rgba"])
            self.assertEqual(samples.setdefault((image, fast), pixels), pixels)
            retained = r["engine"] != "node-api" and r["build"] != "original"
            self.assertEqual(r["retained"], "pass" if retained else "-")
        self.assertEqual(len(samples), 16)
        self.assertTrue(any(samples[key, False] != values for (key, fast), values in samples.items() if fast))

    def test_desktop_sequence_controls(self):
        trials = self.table("desktop-sequences", 20, "aom codec writer mode")
        self.assertEqual(counts(trials, "aom"), {"3.8.2": 6, "3.12.1": 6, "3.15.3": 8})
        hashes = {}
        for r in trials:
            self.assertEqual((r["frames"], r["bytes"]), ("6", "36864"))
            rate = "40/1000" if (r["writer"], r["mode"]) == ("upstream", "default") else "1000/40"
            self.assertEqual(r["vui"], rate if r["codec"] == "heic" else "-")
            hashes[r["aom"], r["codec"], r["writer"], r["mode"]] = r["pixels_sha256"]
        for version in counts(trials, "aom"):
            a = hashes[version, "avif", "rust", "default"]
            self.assertEqual(a, hashes[version, "avif", "upstream", "default"])
            self.assertEqual(a == hashes[version, "avif", "upstream", "ssim"], version != "3.15.3")
            h = hashes[version, "heic", "rust", "default"]
            self.assertEqual(h, hashes[version, "heic", "upstream", "clock"])
            self.assertNotEqual(h, hashes[version, "heic", "upstream", "default"])
        for codec in ("heic", "avif"):
            self.assertNotEqual(hashes["3.15.3", codec, "prior-preset", "default"],
                                hashes["3.15.3", codec, "rust", "default"])
        for target in DESKTOP:
            version = "3.8.2" if target.startswith("linux-") else "3.15.3"
            frames = [r for r in read("p24-sessions-" + target) if r["pixels_sha256"] != "-"]
            self.assertEqual([int(r["index"]) for r in frames], [34, 54, 93, 113])
            for r, codec in zip(frames, ["heic", "avif"] * 2, strict=True):
                self.assertEqual((r["client"], r["check"]), ("sequence", "same"))
                self.assertEqual(r["pixels_sha256"], hashes[version, codec, r["writer"], "default"])

    def test_both_desktop_providers(self):
        desktop = self.table("desktop", 5, "target")
        self.assertEqual(set(counts(desktop, "target")), set(DESKTOP))
        coverage = {}
        for r in desktop:
            target = r["target"]
            calls = self.table("p24-direct-" + target, 465, "symbol")
            sessions = self.table("p24-sessions-" + target, 118, "index")
            for part in ("direct", "sessions"):
                self.assertEqual(digest(f"p24-{part}-{target}"), r[part + "_sha256"])
            self.assertEqual(counts(sessions, "writer"), {"rust": 59, "upstream": 59})
            for c in calls:
                self.assertEqual(c["upstream_calls"], c["rust_calls"])
                self.assertGreater(int(c["rust_calls"]), 0)
                self.assertEqual(coverage.setdefault(c["symbol"], c["clients"]), c["clients"])
            self.assertEqual(total(calls, "rust_calls"), 13941)
        self.assertEqual(len(coverage), 465)

    def test_catalogue_and_cli(self):
        catalogue = self.table("p24-catalogue", 1106, "code subcode")
        self.assertEqual(len(counts(catalogue, "code")), 14)
        self.assertEqual(len(counts(catalogue, "subcode")), 79)
        for r in catalogue:
            self.assertEqual(r["rust_plugin_loading"] != r["upstream_and_builtin"],
                             r["subcode"] == "6003" and r["code"] != "0")
        messages = self.table("p24-messages", 64, "codec mask rgb autocorrect")
        self.assertEqual(counts(messages, "strict"), {"0/0": 48, "2/135": 16})
        for r in messages:
            strict_error = r["codec"] == "heic" and int(r["mask"]) & 4
            self.assertEqual(r["strict"], "2/135" if strict_error else "0/0")
            # Count both retained snapshots for every successful attempt.
            # Autocorrection can add warnings between attempts on the same handle.
            self.assertEqual(int(r["snapshots"]), 4 if strict_error else 8)
            self.assertGreaterEqual(int(r["first"]), 3)
            self.assertGreater(int(r["retry"]), 0)
            self.assertRegex(r["identical_sha256"], "^[0-9a-f]{64}$")
        commands = self.table("p24-cli", 113, "tool case")
        self.assertEqual(counts(commands, "comparison"), {"exact": 84, "container": 29})
        self.assertEqual(counts(commands, "reopens"), {"4": 45, "0": 68})
        for arch in ARCHES:
            plugins = self.table("p24-cli-plugins-" + arch, 20, "codec width height quality")
            self.assertEqual(total(plugins, "successful_reads"), 156)
            for row in plugins:
                self.assertRegex(row["payload_sha256"], "^[0-9a-f]{64}$")
                self.assertEqual(row["successful_reads"] != "8", row["codec"] == "jpeg" and row["quality"] == "20")

    def test_public_images(self):
        cases = self.table("../c-read", 357, "set source path")
        frames = self.table("../c-sequences-public", 119, "codec frame")
        summary = self.table("public", 4, "arch codec")
        for row in summary:
            codec = row["codec"]
            files = [c for c in cases if c["set"] == codec]
            labels = counts(files, "result")
            self.assertEqual(len(files), int(row["files"]))
            for label in ("exact", "both-rejected", "only-rust", "only-original"):
                self.assertEqual(labels[label], int(row[label.replace("-", "_")]))
            self.assertEqual(counts(frames, "codec")[codec], int(row["frames"]))
            self.assertEqual((row["functions"], row["objects"]), ("465", "1"))

    def test_rust_client_migrations(self):
        enums = self.table("enums", 152, "path")
        records = self.table("records", 359, "path")
        for data in (enums, records):
            self.assertEqual(counts(data, "candidate"), {"compiled": len(data)})
        for revision in ("v020", "p23"):
            self.assertEqual([r["path"] for r in enums if r[revision] == "E0004"],
                             ["heif_core::uncompressed::Interleave"])
        self.assertEqual({r["path"]: r["added_field"] for r in records if r["p23"] == "E0027 E0063"},
                         {"heif_core::HevcSps": "separate_colour_plane",
                          "heif_avif::TemporalFrame": "spatial_id",
                          "heif_core::uncompressed::Layout": "multi_y_order"})
        self.assertEqual(counts(records, "v020"), {"compiled": 325, "E0027 E0063": 4, "absent": 30})

    def test_ios_symbol_reader_controls(self):
        # This is a tool-version control using the same archived P23 libraries.
        targets = {(r["platform"], r["arch"], r["form"]): r["sha256"]
                   for r in read("../p23/sdks") if r["platform"].startswith("ios")}
        self.assertEqual(len(targets), 6)
        results = self.table("ios-readers-p23", 18, "platform arch form reader")
        self.assertEqual(counts(results, "reader"), {"18.1.8": 6, "19.1.7": 6, "23.1.5": 6})
        for r in results:
            key = r["platform"], r["arch"], r["form"]
            self.assertEqual(r["library_sha256"], targets[key])
            self.assertEqual(r["stable_names_match"], "True")
            affected = r["reader"] == "18.1.8" and r["form"] == "static"
            expected = 61 if r["arch"] == "x86_64" else 58
            self.assertEqual(int(r["exit"]), int(affected))
            self.assertEqual(r["errors"], r["invalid_attribute"])
            self.assertEqual(int(r["errors"]), expected if affected else 0)

    def test_all_feature_rust_runs_by_crate_harness_and_name(self):
        key = "crate harness test"

        def identity(row):
            return tuple(row[k] for k in key.split())

        tests = self.table("rust-tests", 1671, key)
        self.assertTrue(all(row["x86_64"] or row["aarch64"] for row in tests))
        for arch, simd, regular in (("x86_64", "avx2", 1580), ("aarch64", "neon", 1585)):
            replay = self.table("conditional-" + arch, 79, key)
            self.assertEqual(counts(replay, "result"), {"ok": 79})
            self.assertEqual(counts(replay, "group"), {
                "fixtures": 40, "pinned": 24, "parameters": 6, "modern": 4,
                simd: 2, "av1": 1, "eight-avif": 1, "eight-heic": 1,
            })
            self.assertEqual(counts(tests, arch)["regular"], regular)
            self.assertEqual({identity(r): r[arch] for r in tests if r[arch] not in ("", "regular")},
                             {identity(r): r["group"] for r in replay})
        shared = [r for r in tests if r["aarch64"] and r["x86_64"]]
        self.assertEqual(len(shared), 1575 + 77)
        self.assertEqual(sum(r["x86_64"] == "regular" for r in shared), 1575)
        self.assertTrue(all(r["x86_64"] == r["aarch64"] for r in shared))
        for r in tests:
            if not r["x86_64"]:
                self.assertIn("neon", r["test"])
            if not r["aarch64"] and "avx2" not in r["test"]:
                self.assertIn(r["test"], (
                    "color::tests::deferred_rgb8_reuses_the_buffer_after_planes_drop",
                    "stream::tests::unaligned_streaming_rows_keep_guards_and_publish_on_error",
                ))

    def test_seek_trials_are_additive_and_preserve_first_missing_frame(self):
        keys = "file target_ms"
        before = self.table("gst-preflight-x86_64", 127, keys)
        pinned = self.table("../p23/p232-entry", 127, keys)
        changed = [(a, b) for a, b in zip(before, pinned, strict=True) if a != b]
        (missing, expected), = changed
        self.assertEqual((missing["file"], missing["target_ms"]), ("switches-stsd-flat.mp4", "80"))
        self.assertEqual(expected["gst"], "match")
        self.assertEqual(missing, dict(expected, gst="no-output", gst_ms="", gst_duration_ms="",
                                       gst_sha256="", gst_raw_ms=""))
        self.assertEqual(self.table("gst-first-x86_64", 127, keys), pinned)
        arm = self.table("gst-first-aarch64", 127, keys)
        (lost, end), = [(a, b) for a, b in zip(arm, pinned, strict=True) if a != b]
        self.assertEqual((end["file"], end["target_ms"], end["gst"], end["ffmpeg"]),
                         ("switches-hev1-flat.mp4", "440", "match", "match"))
        self.assertEqual(lost, dict(end, gst="no-output", gst_ms="", gst_duration_ms="",
                                   gst_sha256="", gst_raw_ms=""))
        files = {"switch.mov", "switches-stsd-flat.mp4", "switches-hvc1-flat.mp4",
                 "switches-hev1-flat.mp4"}
        inputs = {}
        for stem, hosts in (("gst-entry", ARCHES), ("gst-entry-first", ARCHES),
                            ("gst-entry-local", ("x86_64",)),
                            ("gst-entry-rs", ("x86_64",))):
            trials = self.table(stem, 64 * len(hosts), "arch file trial")
            self.assertEqual({(r["arch"], r["file"], int(r["trial"])) for r in trials},
                             set(product(hosts, files, range(1, 17))))
            for r in trials:
                self.assertEqual(r["target_ms"], "80")
                self.assertRegex(r["input_sha256"], "^[a-f0-9]{64}$")
                self.assertEqual(inputs.setdefault(r["file"], r["input_sha256"]), r["input_sha256"])
                self.assertEqual((r["libde265"], r["direct_frames"]), ("1.1.3", "64"))
                self.assertEqual(r["direct_sha256"], "fdcec2181578fb26ef1c7803b1a871a93eaefba1bce4e794c6c350098957f75b")
                self.assertIn(r["gst"], ("match", "no-output", "no-preroll", "timeout"))
                self.assertEqual(r["gst_sha256"], expected["reference_sha256"] if r["gst"] == "match" else "")
                self.assertTrue(r["decoder_plugin"])
                self.assertTrue({r["invalid_size"], r["map_error"]} <= {"0", "1"})
        self.assertEqual(inputs["switch.mov"], "a68ed4d72c8a798c845910ff29f3a356b0199342075eff446f9cc0a0ba355913")

    def test_same_gstreamer_plugin_alternating_decoder_libraries(self):
        trials = self.table("gst-entry-paired", 128, "arch file trial provider")
        libraries = {"libde265": "54b2188be0a1ad85b71773f8df2787143c8ed9c61abf7e2fe499f3d9e7c25e5f",
                     "libde265-rs": "6e63bf556307c253e0e820db52fd73b119fe51f3348a40a6ac2da23151517483"}
        files = {r["file"]: r["input_sha256"] for r in read("gst-entry-local")}
        control = read("gst-entry-rs")[0]
        self.assertEqual({(r["file"], int(r["trial"]), r["provider"]) for r in trials},
                         set(product(files, range(1, 17), libraries)))
        for r in trials:
            first = "libde265" if int(r["trial"]) % 2 else "libde265-rs"
            self.assertEqual(r["position"], "1" if first == r["provider"] else "2")
            self.assertEqual(r["decoder_sha256"], libraries[r["provider"]])
            self.assertEqual(r["input_sha256"], files[r["file"]])
            for field in ("arch", "target_ms", "decoder_plugin", "direct_frames", "direct_sha256"):
                self.assertEqual(r[field], control[field])
            self.assertIn(r["gst"], ("match", "no-output", "no-preroll", "timeout"))
            self.assertEqual(r["gst_sha256"], control["gst_sha256"] if r["gst"] == "match" else "")
            self.assertTrue({r["invalid_size"], r["map_error"]} <= {"0", "1"})

    def test_platform_observations_retain_raw_differences(self):
        panels = self.table("platform-comparison", 111, "phase panel")
        actual = {(r["phase"], r["panel"]): int(r["rows"]) for r in panels}
        expected = {(phase, r["panel"]): int(r["rows_per_host"])
                    for phase in ("p22", "p23", "p24") for r in read(phase + "-pair")}
        self.assertEqual(actual, expected)
        labels = {(r["phase"], r["panel"]): r["host_label"] for r in panels if r["host_label"]}
        self.assertEqual(labels, {("p22", "p222-prefix"): "arch", ("p22", "p222-reader"): "arch",
                                  ("p24", "p24-direct-linux"): "target",
                                  ("p24", "p24-sessions-linux"): "target"})
        changes = self.table("platform-differences", total(panels, "differing_fields"), "phase panel row_key field")
        for p in panels:
            rows = [r for r in changes if (r["phase"], r["panel"]) == (p["phase"], p["panel"])]
            self.assertEqual(len(rows), int(p["differing_fields"]))
            self.assertEqual(len({r["row_key"] for r in rows}), int(p["different"]))
            self.assertEqual(int(p["identical"]) + int(p["different"]), int(p["rows"]))
            if p["phase"] == "p24":
                self.assertFalse(rows)
        allowed = {
            ("p22", "presentation"): {"pcm_sha256"},
            ("p23", "p234-pool"): {"before_hwm_kib", "after_hwm_kib"},
            ("p23", "p235-parallel-alpha"): {"upstream_flags"},
            ("p23", "p235-camera"): {"retained_max_px", "axes_max_px"},
            ("p23", "p235-display"): {"source_max16"},
            ("p23", "p235-pools"): {"observed_tasks", "first", "limits", "factories"},
        }
        for row in changes:
            self.assertNotEqual(row["aarch64"], row["x86_64"])
            self.assertIn(row["field"], allowed[row["phase"], row["panel"]])
        self.assertEqual(counts(changes, "field")["pcm_sha256"], 12)

    def test_previous_linux_and_color_evidence(self):
        panels = self.table("regression", 197, "panel file")
        self.assertEqual(total(panels, "rows"), 26700)
        matrix = self.table("conversions", 24, "arch sharp rounding report")
        self.assertEqual(total(matrix, "rows"), 2632)
        for row in matrix:
            path = ROOT / "docs" / row["reference"]
            self.assertEqual(sha256(path.read_bytes()).hexdigest(), row["sha256"])

    def test_installed_release_clients(self):
        rows = self.table("installed", 8, "arch package options decoder_sha256")
        builds = {r["decoder_sha256"] for r in read("gst-entry-paired")}
        self.assertEqual({(r["arch"], r["package"], r["options"], r["decoder_sha256"]) for r in rows},
                         set(product(["x86_64"], ["libheif", "libheif-static"], ["off", "on"], builds)))
        for r in rows:
            enabled = r["options"] == "on"
            self.assertEqual(r["collections"], "4")
            self.assertEqual(r["pixels_sha256"], "9653185f0a5663e400ba1c4b2e31f2bc3d59161bf34ab34e9500eded1c99ed72")
            self.assertEqual(r["write_status"], "0/0 9/5000 1 0/0 9/5000 0/0 1" if enabled
                             else "0/0 4/0 0 4/0 4/0 4/0 0")
            self.assertEqual((r["axis_symbols"], r["indexed_tiles"]), ("2", "120") if enabled else ("0", "0"))

    def test_install_replay_reverses_only_the_decoder_order(self):
        for suffix, count in (("", 4), ("-public", 1)):
            original = read("installed" + suffix)
            reversed_order = read("installed-reverse" + suffix)
            self.assertEqual(len(original), 2 * count)
            self.assertNotEqual(original[0]["decoder_sha256"], original[-1]["decoder_sha256"])
            self.assertEqual(reversed_order, original[count:] + original[:count])

    def test_installed_public_clients_keep_reference_codec_fixed(self):
        rows = self.table("installed-public", 2, "decoder_sha256")
        builds = {r["provider"]: r["decoder_sha256"] for r in read("gst-entry-paired")}
        self.assertEqual({r["decoder_sha256"] for r in rows}, set(builds.values()))
        for r in rows:
            self.assertEqual(r["reference_decoder"], builds["libde265"])
            self.assertEqual((r["files"], r["copy"], r["brand"]), ("357", "353", "353"))
            self.assertEqual(r["public_write_sha256"], digest("p24-public-write"))

    def test_player_replays_match_each_recorded_sample(self):
        report = ROOT / "benchmarks/sequence/p232/tail_report.py"
        subprocess.run([sys.executable, report, HERE, "--check"], check=True, stdout=subprocess.PIPE)
        summary = self.table("gst-tail-summary", 114, "host provider file mode target_ms")
        self.assertEqual(total(summary, "trials"), 1824)
        singles = [r for r in summary if r["mode"] == "single"]
        seeks = [r for r in summary if r["mode"] == "ordered"]
        self.assertEqual((total(singles, "trials"), total(seeks, "trials")), (384, 1440))
        self.assertEqual({r["host"] for r in summary}, {"local", *ARCHES})
        for provider, totals, switch in (
                ("libde265", (912, 749, 95, 0, 20, 48), (144, 48, 95, 0, 1, 0)),
                ("libde265-rs", (912, 816, 0, 96, 0, 0), (144, 48, 0, 96, 0, 0))):
            fields = "trials match different-size different-time no-output timeout".split()
            subset = [r for r in summary if r["provider"] == provider]
            middle = [r for r in subset if r["target_ms"] == "160"]
            self.assertEqual(tuple(total(subset, k) for k in fields), totals)
            self.assertEqual(tuple(total(middle, k) for k in fields), switch)
            self.assertEqual(total([r for r in middle if r["file"] == "switches-hev1-flat.mp4"], "match"), 48)
        for r in summary:
            self.assertLessEqual(int(r["stop_timeout"]), int(r["timeout"]))
            self.assertLessEqual(int(r["matched_before_timeout"]), int(r["timeout"]))

    def test_resolution_switch_preserves_wrong_sample_and_shutdown_details(self):
        pinned = {r["target_ms"]: r for r in read("../p23/p232-entry")
                  if r["file"] == "switches-stsd-flat.mp4"}
        for host in (*ARCHES, "local"):
            for trial in read("gst-tail-" + host):
                rust = trial["provider"] == "libde265-rs"
                if trial["file"] == "switch.mov":
                    status = "match" if rust else "timeout"
                    self.assertEqual(trial["last"], status)
                    if not rust:
                        self.assertEqual((trial["observed"], trial["phase"]), ("no-output", "stop"))
                    continue
                if trial["mode"] != "ordered":
                    continue
                sample = json.loads(trial["samples"])[2]
                if trial["file"] == "switches-hev1-flat.mp4":
                    self.assertEqual(sample, [pinned["160"]["reference_sha256"], 160_000_000, 40_000_000,
                                              128, 128, 160_000_000])
                elif rust:
                    self.assertEqual(sample, [pinned["80"]["reference_sha256"], 240_000_000, 40_000_000,
                                              128, 256, 240_000_000])
                elif sample != "no-output":
                    self.assertEqual(sample, [pinned["160"]["gst_sha256"], 160_000_000, 40_000_000,
                                              128, 256, 160_000_000])

    def test_player_reports_include_failed_runs(self):
        runs = self.table("player-runs", 8, "phase arch")
        self.assertEqual({(r["phase"], r["arch"]) for r in runs},
                         set(product(("preflight", "first", "repeat", "paired"), ARCHES)))
        receipts = {r["id"]: r for r in read("artifacts")}
        revision, = {r["revision"] for r in read("workflows")}
        by_phase = {}
        for r in runs:
            phase, arch = r["phase"], r["arch"]
            self.assertEqual(by_phase.setdefault(phase, r["run_id"]), r["run_id"])
            self.assertEqual(r["conclusion"], "failure" if phase in ("preflight", "first") else "success")
            self.assertRegex(r["revision"], "^[a-f0-9]{40}$")
            self.assertRegex(r["sha256"], "^[a-f0-9]{64}$")
            self.assertGreater(int(r["bytes"]), 0)
            self.assertEqual(r["artifact"], ("player-" if phase == "paired" else "reports-") + arch)
            self.assertEqual(r["path"], "tail.csv" if phase == "paired" else "p23/p232-entry.csv")
            self.assertEqual(r["rows"], "224" if phase == "paired" else "127")
            expected = {"preflight": "gst-preflight-x86_64" if arch == "x86_64" else "../p23/p232-entry",
                        "first": "gst-first-" + arch, "repeat": "../p23/p232-entry",
                        "paired": "gst-tail-" + arch}[phase]
            self.assertEqual(r["evidence"], expected + ".csv")
            self.assertEqual(r["table_sha256"], digest(expected))
            if phase in ("first", "repeat"):
                self.assertEqual(r["revision"], revision)
                file = "gst-entry-first" if phase == "first" else "gst-entry"
                data = (HERE / (file + ".csv")).read_bytes().splitlines(keepends=True)
                part = data[0] + b"".join(line for line in data[1:] if line.startswith(arch.encode() + b","))
                self.assertEqual(sha256(part).hexdigest(), r["cold_sha256"])
            else:
                self.assertEqual(r["cold_sha256"], "")
            if phase == "repeat":
                for field in ("run_id", "artifact", "bytes", "sha256"):
                    self.assertEqual(r[field], receipts[r["id"]][field])
            else:
                self.assertNotIn(r["id"], receipts)
        self.assertEqual(len(set(by_phase.values())), 4)

    def test_candidate_and_archive_receipts(self):
        runs = self.table("workflows", 12, "purpose")
        owners = {r["run_id"]: r["purpose"] for r in runs}
        self.assertEqual(len(owners), len(runs))
        revision, = {r["revision"] for r in runs}
        self.assertRegex(revision, "^[0-9a-f]{40}$")
        self.assertIn(revision, (ROOT / "docs/p24.zh-CN.md").read_text(encoding="utf-8"))
        self.assertIn(revision, (ROOT / "docs/upgrading-0.3.md").read_text(encoding="utf-8"))
        for r in runs:
            self.assertEqual(r["conclusion"], "success")
            self.assertEqual(r["trigger"], "push" if r["purpose"] == "ci" else "workflow_dispatch")
            self.assertLessEqual(r["started_utc"], r["completed_utc"])
            self.assertGreater(int(r["attempt"]), 0)
        amounts = {"linux": 9, "arm-codecs": 7, "linux-sdk": 4, "desktop-sdk": 2, "desktop-control": 2,
                   "offline-sdk": 5, "colour": 8, "android": 2, "ios": 2, "portable": 1, "browser": 1}
        archives = self.table("artifacts", sum(amounts.values()), "id")
        self.assertEqual(Counter(owners[r["run_id"]] for r in archives), amounts)
        payloads = {(owners[r["run_id"]], r["artifact"]): r for r in archives}
        self.assertEqual(len(payloads), len(archives))
        for (purpose, name), r in payloads.items():
            self.assertRegex(r["sha256"], "^[0-9a-f]{64}$")
            self.assertGreater(int(r["bytes"]), 0)
            hosted = purpose in {"android", "ios"} and name == f"mobile-{purpose}-candidate"
            self.assertEqual(r["digest_source"], "hosted" if hosted else "checked")
        receipts = self.table("mobile-receipts", 2, "platform")
        for r in receipts:
            platform = r["platform"]
            self.assertIn((platform, "mobile-" + platform + "-audit"), payloads)
            raw = payloads[platform, f"mobile-{platform}-candidate"]
            self.assertEqual((r["commit"], r["artifact_sha256"], r["bytes"]),
                             (revision, raw["sha256"], raw["bytes"]))
            packages = {s["package_sha256"] for s in read("sdks") if s["platform"].split("-")[0] == platform}
            self.assertEqual(len(packages), {"android": 1, "ios": 2}[platform])
            self.assertEqual(int(r["packages"]), len(packages))

    def test_candidate_sdk_binaries(self):
        revision, = {r["revision"] for r in read("workflows")}
        for stem in ("sdks", "sdk-control", "sdk-linux", "default-sdk", "offline"):
            self.assertEqual({r["commit"] for r in read(stem)}, {revision})
        kits = self.table("sdks", 19, "platform arch form")
        controls = self.table("sdk-control", 5, "platform arch form")
        targets = {(r["platform"], r["arch"], r["form"]): r for r in kits}
        platforms = [("linux", a) for a in ARCHES] + [("macos", "arm64"), ("windows", "x86_64"),
                     ("android", "x86_64"), ("android", "aarch64"), ("ios", "arm64"),
                     ("ios-sim", "arm64"), ("ios-sim", "x86_64")]
        expected = {(*p, form) for p in platforms for form in ("shared", "static")}
        self.assertEqual(set(targets), expected | {("macos", "arm64", "framework")})
        self.assertEqual(len({r["package_sha256"] for r in kits}), 7)
        for r in kits + controls:
            self.assertEqual((r["functions"], r["objects"]), ("465", "1"))
            self.assertGreater(int(r["bytes"]), 0)
            for k in ("sha256", "package_sha256"):
                self.assertRegex(r[k], "^[0-9a-f]{64}$")
            if r["platform"] in ("android", "ios", "ios-sim"):
                self.assertEqual((r["link_codecs"], r["on_demand"]), ("none", "none"))
        for r in controls:
            self.assertIn(r["platform"], ("macos", "windows"))
            first = targets[r["platform"], r["arch"], r["form"]]
            for key in ("link_codecs", "on_demand"):
                self.assertEqual(r[key], first[key])
        for r in self.table("apple", 6, "platform arch form"):
            self.assertTrue(r["platform"].startswith("ios"))
            self.assertEqual(r["sha256"], targets[r["platform"], r["arch"], r["form"]]["sha256"])
            self.assertEqual(r["untagged_asm"], "0")
            self.assertEqual(int(r["objects"]), int(r["tagged_ios14"]) + int(r["legacy_ios10"]))

    def test_linux_sdk_consumers(self):
        def by_cpu(stem):
            result = {r["arch"]: r for r in self.table(stem, 2, "arch")}
            self.assertEqual(set(result), set(ARCHES))
            return result

        default, sdk, offline = map(by_cpu, ("default-sdk", "sdk-linux", "offline"))
        kits = {(r["arch"], r["form"]): r for r in read("sdks") if r["platform"] == "linux"}
        for arch in ARCHES:
            self.assertEqual(offline[arch]["stable_exports"], "466")
            self.assertEqual(sdk[arch]["decoder_sha256"], default[arch]["decoder"])
            for form in ("static", "shared"):
                self.assertEqual(kits[arch, form]["sha256"], sdk[arch][form + "_sha256"])
            for field, name in (("public", "sdk-rust"), ("frames", "../c-sequences-public"),
                                ("wide", "sdk-wide"), ("static_sequences", "sdk-static")):
                self.assertEqual(sdk[arch][field + "_sha256"], digest(name))
        rust = self.table("sdk-rust", 357, "set source path")
        self.assertEqual(counts(rust, "stage"), {"ok": 351, "read": 4, "decode": 2})
        for primary, record in zip(read("../c-read"), rust, strict=True):
            for k, value in record.items():
                column = k if k in {"set", "source", "path", "input"} else "rust_" + k
                self.assertEqual(value, primary[column])
        wide = self.table("sdk-wide", 87, "source path format")
        self.assertEqual(counts(wide, "format"), dict.fromkeys(("native", "rgba-le", "rgba-be"), 29))
        self.assertEqual({r["bits"] for r in wide}, {"10", "12"})
        cases = self.table("sdk-static", 8, "codec gop case")
        self.assertEqual(counts(cases, "codec"), {"HEIC": 4, "AVIF": 4})
        for r in cases:
            self.assertEqual((r["writer"], r["timing_metadata"], r["equal_pixels"]),
                             ("static", "exact", r["frames"]))

    def test_desktop_rebuild_and_simulators(self):
        history = self.table("history", 28, "host panel")
        self.assertEqual(history, read("../p23/desktop"))
        controls = self.table("desktop-control", 30, "host panel")
        snapshots = {(r["host"], r["panel"]): r for r in controls}
        for r in history:
            if not r["host"].startswith("linux"):
                self.assertEqual(snapshots[r["host"], r["panel"]], r)
        for target in DESKTOP[2:]:
            host = target if target.startswith("macos") else "windows-x86_64-gnu"
            for report in ("direct", "sessions"):
                stem = f"p24-{report}-{target}"
                self.assertEqual(snapshots[host, stem]["sha256"], digest(stem))
        mobile = self.table("mobile", 12, "platform arch target form client version")
        self.assertEqual(mobile, read("../p23/mobile"))
        self.assertEqual(Counter((r["target"], r["result"]) for r in mobile),
                         {("emulator", "ran"): 4, ("device", "linked-only"): 4,
                          ("simulator", "linked-only"): 2, ("simulator", "ran"): 2})
        for r in mobile:
            if r["result"] == "ran":
                self.assertEqual(r["large_grid"], "100fa22a39ccee22")
                if r["foreground"] == "displayed":
                    self.assertEqual(r["cold_restart"], r["large_grid"])
            else:
                self.assertFalse(any(r[k] for k in ("large_grid", "cancel", "foreground", "cold_restart", "pressure")))

    def test_desktop_rebuilds_report_original_binary_differences(self):
        rows = self.table("desktop-rebuilds", 10, "build platform form")
        for label, table in (("first", "sdks"), ("second", "sdk-control")):
            artifacts = {(r["platform"], r["form"]): r for r in read(table)
                         if r["platform"] in ("windows", "macos")}
            subset = {(r["platform"], r["form"]): r for r in rows if r["build"] == label}
            self.assertEqual(artifacts.keys(), subset.keys())
            for key, row in subset.items():
                counterpart = artifacts[key]
                self.assertEqual((row["sha256"], row["bytes"]), (counterpart["sha256"], counterpart["bytes"]))
            apple = subset["macos", "shared"]
            self.assertRegex(apple["code_sha256"], "^[0-9a-f]{64}$")
            for col in ("compiler", "sdk", "code_sha256"):
                self.assertEqual(subset["macos", "framework"][col], apple[col])
        apple = [r for r in rows if (r["platform"], r["form"]) == ("macos", "shared")]
        self.assertEqual({(r["compiler"], r["sdk"]) for r in apple},
                         {("17.0.0", "15.5.0"), ("21.0.0", "26.5.0")})
        self.assertEqual(len({r["code_sha256"] for r in apple}), 2)
        dll = [r for r in rows if (r["platform"], r["form"]) == ("windows", "shared")]
        self.assertNotEqual(dll[0]["sha256"], dll[1]["sha256"])
        for col in ("code_sha256", "pe_remainder_sha256"):
            self.assertEqual(dll[0][col], dll[1][col])
            self.assertRegex(dll[0][col], "^[0-9a-f]{64}$")
        meta = [{int(k): int(v).to_bytes(4, "little") for k, v in
                 (item.split("=") for item in r["pe_metadata"].split())} for r in dll]
        self.assertEqual(meta[0].keys(), meta[1].keys())
        self.assertEqual(len(meta[0]), 3)
        self.assertEqual(sum(x != y for k in meta[0] for x, y in zip(meta[0][k], meta[1][k])), 3)
        self.assertEqual(len({r["sha256"] for r in rows
                              if (r["platform"], r["form"]) == ("windows", "static")}), 1)

    def test_native_packages_from_first_and_repeat_jobs(self):
        records = self.table("linux-rebuilds", 4, "phase arch")
        sources = {(r["phase"], r["arch"]): r for r in read("player-runs")}
        archives = {(r["run_id"], r["artifact"]): r for r in read("artifacts")}
        for arch in ARCHES:
            rows = [r for r in records if r["arch"] == arch]
            self.assertEqual({r["phase"] for r in rows}, {"first", "repeat"})
            for r in rows:
                source = sources[r["phase"], arch]
                for field in ("run_id", "revision"):
                    self.assertEqual(r[field], source[field])
                self.assertEqual(r["files"], "47")
                self.assertEqual(r["artifact"], "candidate-" + arch)
                self.assertGreater(int(r["package_bytes"]), 0)
                for key in ("sha256", "package_sha256", "static_sha256", "shared_sha256"):
                    self.assertRegex(r[key], "^[a-f0-9]{64}$")
                if r["phase"] == "repeat":
                    archive = archives[r["run_id"], r["artifact"]]
                    for field in ("bytes", "sha256"):
                        self.assertEqual(r[field], archive[field])
            for key in ("package_bytes", "package_sha256", "static_sha256", "shared_sha256"):
                self.assertEqual(rows[0][key], rows[1][key])
