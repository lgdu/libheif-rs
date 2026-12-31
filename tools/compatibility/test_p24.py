# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recompute P24 findings from the published observations, without CI downloads.

Only the historic starting inventory is frozen here. A new feature verdict
does not require editing tests for this round of observations.
"""
from collections import Counter
import csv
from hashlib import sha256
from itertools import product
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
        panels = self.table("p24-pair", 29, "panel")
        self.assertEqual(total(panels, "rows_per_host"), 4360)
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
