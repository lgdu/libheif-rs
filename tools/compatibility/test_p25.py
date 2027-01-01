# SPDX-License-Identifier: LGPL-3.0-or-later
"""Offline invariants for P25. Keep the original's observations separate from policy."""
from collections import Counter
from hashlib import sha256
from itertools import product
from math import prod
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from p25_review import DECISIONS, DIR, configs, index, read


ARCHES = ("x86_64", "aarch64")
OK = "0/0"
LIMIT = "6/1000"


def table(name):
    return read(DIR / f"{name}.csv")


def keyed(name, columns):
    return index(table(name), *columns.split())


def counts(rows, field):
    return Counter(row[field] for row in rows)


def total(rows, field):
    return sum(int(row[field]) for row in rows)


def digest(name):
    return sha256((DIR / f"{name}.csv").read_bytes()).hexdigest()


class Documents(unittest.TestCase):
    def test_reused_metadata_id_belongs_to_the_current_revision(self):
        records = keyed("reused-ids", "codec storage edit")
        groups = list(product(("heic", "avif"), ("mdat", "idat")))
        self.assertEqual(set(records), {(*k, str(n)) for k in groups for n in range(1, 17)})
        for k in groups:
            rows = [records[(*k, str(n))] for n in range(1, 17)]
            self.assertEqual(len(counts(rows, "added_sha256")), 16)
            self.assertEqual(len(counts(rows, "restored_sha256")), 1)
            for i, r in enumerate(rows):
                self.assertEqual((r["reused_id"], int(r["old_owners"]), int(r["rejected"])), ("2", i, i + 1))
                for field in ("stale", "reloaded_add", "reloaded_remove"):
                    self.assertEqual(r[field], "5/2000")
                for field in ("added_sha256", "restored_sha256"):
                    self.assertRegex(r[field], r"^[a-f0-9]{64}$")
                self.assertNotEqual(r["added_sha256"], r["restored_sha256"])
        self.assertEqual(total(records.values(), "rejected"), 544)

    def test_shared_storage_counts_against_bitmasks(self):
        # Compute the coverage of each interval as a 4-bit mask instead of
        # walking byte ranges like the C client or the Rust storage writer.
        spans = [(start, ((1 << width) - 1) << start)
                 for start in range(4) for width in range(1, 5 - start)]
        expected = {}
        for a, b, x, y in product(spans, repeat=4):
            left, right = a[1] | b[1], x[1] | y[1]
            common = left & right
            key = ("disjoint" if not common else "equal" if left == right else
                   "contained" if common == left else "containing" if common == right else "partial")
            group = expected.setdefault(key, Counter())
            group["layouts"] += 1
            group["descending"] += int(a[0] > b[0] or x[0] > y[0])
            group["repeated"] += int(a == b or x == y)
            group["first_reclaimed"] += (left & ~right).bit_count()
            group["total_reclaimed"] += (left | right).bit_count()
        cases = keyed("shared-extents", "codec storage relation")
        self.assertEqual(set(cases), set(product(("heic", "avif"), ("idat", "mdat"), expected)))
        self.assertEqual(total(cases.values(), "layouts"), 40000)
        self.assertEqual(len(counts(cases.values(), "input_and_outputs_sha256")), 20)
        for (_, storage, key), row in cases.items():
            self.assertEqual(row["stale"], "5/2000")
            self.assertRegex(row["input_and_outputs_sha256"], r"^[0-9a-f]{64}$")
            for field, n in expected[key].items():
                if storage == "mdat" and field.endswith("_reclaimed"):
                    n = 0
                self.assertEqual(int(row[field]), n, (storage, key, field))

    def test_public_input_identity_and_repeat_restoration(self):
        keys = "codec source path"
        old = keyed("../p24/p24-public-write", keys)
        current = keyed("p25-public-edit", keys)
        self.assertEqual(current.keys(), old.keys())
        self.assertEqual(counts(current.values(), "codec"), {"HEIC": 106, "AVIF": 251})
        self.assertEqual(counts(current.values(), "action"),
                         {"switch": 14, "reselect": 339, "read-error": 4})
        for key, row in current.items():
            for field in ("input_sha256", "original_reopen", "rust_reopen"):
                self.assertEqual(row[field], old[key][field], (key, field))
            for side in ("original", "rust"):
                self.assertEqual(row[side].split()[0], old[key][side].split()[0], key)
            self.assertEqual(row["editable"].split()[:5], row["rust"].split())
            if row["action"] == "read-error":
                self.assertFalse(row["rust"].startswith(OK))
                self.assertFalse(row["added_sha256"] or row["restored_sha256"] or row["packets"])
                continue
            opened, primary, other, number, written, block = row["editable"].split()
            self.assertEqual((opened, written), (OK, OK))
            self.assertEqual(primary != other, row["action"] == "switch")
            self.assertEqual(primary != other, int(number) > 1)
            self.assertNotIn(block, (primary, other))
            self.assertGreaterEqual(int(row["packets"]), int(number))
            for field in ("added_sha256", "restored_sha256"):
                self.assertRegex(row[field], r"^[a-f0-9]{64}$")
            self.assertNotEqual(row["added_sha256"], row["restored_sha256"])

    def test_old_handles_after_replacement_and_retry(self):
        pairs = keyed("p25-epochs", "codec order first second library")
        modes = ("file", "copy", "borrow", "callback")
        self.assertEqual(pairs.keys(), set(product(("heic", "avif"), "01", modes, modes,
                                                   ("upstream", "rust"))))
        for key, r in pairs.items():
            a, b = r["source"], r["replacement"]
            self.assertNotEqual(a, b)
            self.assertEqual((r["current"], r["failed"], r["retry"]), (b, "2/0", a))
            self.assertEqual((r["old"], r["old_after"], r["second_after"]),
                             (a, a, b) if r["library"] == "rust" else (b, a, a), key)

    def test_compact_explicit_range_beats_bitstream(self):
        data = keyed("p25-mini", "codec mode full")
        self.assertEqual(data.keys(), set(product(("heic", "avif"), ("implicit", "explicit", "override"), "01")))
        for (_, mode, full), r in data.items():
            self.assertEqual(r["ffprobe"], "pc" if full == "1" else "tv")
            self.assertEqual(int(r["mini"]), int(full) ^ (mode == "override"))
            self.assertTrue(r["original_input"].strip())
            self.assertEqual(len({r[f"{side}_{form}"] for side in ("original", "rust")
                                  for form in ("input", "mini")}), 1)

    def test_reused_extents_budget_logical_bytes(self):
        rows = table("p25-extents")
        self.assertEqual(len(rows), 48)
        for r in rows:
            n = 9 * int(r["repeats"])
            self.assertEqual(int(r["size"]), n)
            self.assertEqual(r["original"], LIMIT if int(r["block"]) == n - 1 else OK)
            self.assertEqual(r["rust"], LIMIT if n - 1 in (int(r["block"]), int(r["total"])) else OK)
            if r["rust"] == OK:
                self.assertTrue(r["rust_bytes"])
                self.assertEqual(r["rust_bytes"], r["original_bytes"])
            else:
                self.assertFalse(r["rust_bytes"])

    def test_xmp_checks_account_for_both_live_buffers(self):
        rows = table("p25-xmp")
        self.assertEqual(len(rows), 120)
        for r in rows:
            n = int(r["size"])
            self.assertEqual(n, 1305)
            valid = r["case"] in {"raw", "wrapped"}
            block, live = int(r["block"]), int(r["total"])
            too_small = (0 < block < n or 0 < live < n + int(r["payload"]))
            self.assertEqual(r["rust"], LIMIT if too_small else OK if valid else "2/150")
            raw = r["case"].startswith("raw")
            self.assertEqual(r["original"], ("2/150" if not raw else LIMIT if 0 < block < n else OK))
            for side in ("original", "rust"):
                self.assertEqual(r[f"{side}_bytes"], "d5f0027d6460777e" if r[side] == OK else "")

    def test_tili_axis_product_before_allocating(self):
        rows = table("p25-tiles")
        self.assertEqual(counts(rows, "rust"), {OK: 64, LIMIT: 32})
        for r in rows:
            w, h, *rest = map(int, r["layout"].split("."))
            dims = rest[5:]
            self.assertEqual(len(dims), rest[4])
            n = w * h * prod(dims)
            self.assertEqual(int(r["size"]), n)
            self.assertEqual(r["original"], OK)
            self.assertTrue(r["original_pixels"])
            allowed = int(r["cap"]) >= n
            self.assertEqual(r["rust"], OK if allowed else LIMIT)
            self.assertEqual(r["rust_pixels"], r["original_pixels"] if allowed else "")


class ConcurrentClients(unittest.TestCase):
    def test_racing_returns_and_unloads(self):
        data = table("p25-ordered")
        self.assertEqual(counts(data, "same_result"), {"0": 6, "1": 570})
        self.assertEqual(total(data, "unload_in_decode"), 192)
        for r in data:
            threads, strict, mask, limit, stop = (int(r[f]) for f in
                ("threads", "strict", "failed_mask", "limit_tile", "cancel_poll"))
            submitted = int(r["left"]) + int(r["right"])
            self.assertEqual(int(r["freed"]), submitted)
            self.assertEqual(int(r["polls"]), submitted)
            self.assertEqual((r["init"], r["cleanup"], r["begin"]), ("1", "1", "1"))
            self.assertEqual(r["upstream_early_cleanup"], "0")
            self.assertEqual(r["rust_final_mapping"], "0" if r["dynamic"] == "1" else "-1")
            lost_race = (threads == 2 and not strict and not limit and not stop and mask == 3)
            self.assertEqual(r["rust"] != r["upstream"], lost_race)
            self.assertEqual(int(r["same_result"]), int(not lost_race))
            if lost_race:
                self.assertEqual((r["upstream"], r["rust"]), ("7/101", "7/100"))
            elif r["rust"] == OK:
                self.assertEqual(r["cleared"], "1")
            if mask == 0 and stop:
                self.assertEqual(r["rust"], "12/0")

    def test_local_warning_and_flush(self):
        data = table("p25-local")
        self.assertEqual(counts(data, "same_result"), {"0": 8, "1": 48})
        for r in data:
            self.assertEqual(r["rust_warning"], r["upstream_warning"])
            self.assertEqual(r["upstream"], OK)
            self.assertEqual(r["rust"], "7/100" if r["case"] == "flush-error" else OK)
            self.assertEqual(int(r["freed"]), 2 if r["case"].startswith("grid") else 1)

    def test_premultiplication_uses_the_first_reference(self):
        rows = table("p25-association")
        self.assertEqual(counts(rows, "same_flag"), {"1": 160, "0": 32})
        self.assertEqual(total(rows, "trials"), 384)
        planes = {}
        for r in rows:
            first = max(0, int(r["first_or_serial"]))
            self.assertEqual(int(r["upstream"]), int(r["flags"][first] == "p"))
            self.assertEqual(int(r["rust"]), int(r["flags"][0] == "p"))
            self.assertEqual(int(r["same_flag"]), int(r["rust"] == r["upstream"]))
            self.assertEqual(planes.setdefault(r["chroma"], r["planes"]), r["planes"])
        self.assertEqual(len(planes), 4)

    def test_centers_and_region_scaling(self):
        rows = table("p25-centers")
        self.assertEqual(counts(rows, "compression"), dict.fromkeys(("raw", "deflate", "zlib", "brotli"), 48))
        self.assertEqual((total(rows, "stored"), total(rows, "display")), (36864, 22464))
        self.assertEqual((total(rows, "native_points"), total(rows, "scaled_points")), (37248, 12480))
        self.assertEqual(total(rows, "native_center_difference"), 0)
        self.assertEqual(total(rows, "scaled_center_difference"), 12480)
        self.assertEqual(total(rows, "native_legacy_difference"), 96 * 182)
        self.assertEqual(total(rows, "scaled_legacy_difference"), 96 * 58)

    def test_precision_profiles_separate_unwritten_tail(self):
        cases = keyed("p25-precision-summary", "arch native sharp route")
        order = keyed("p25-order-summary", "arch native sharp")
        self.assertEqual(order.keys(), set(product(ARCHES, "01", "01")))
        self.assertEqual(len(cases), 40)
        for key, data in order.items():
            fma = key[:2] == ("aarch64", "1")
            self.assertEqual((int(data["samples"]), int(data["paths_delta"])), (152658, 1105))
            selected = "red_blue" if fma else "separate"
            for column in ("separate", "blue", "red", "red_blue", "green", "green_blue"):
                self.assertEqual(int(data[column]) == 0, column == selected)
            rows = [cases[(*key, route)] for route in ("422", "444", "up", "rgb", "back")]
            self.assertEqual(total(rows, "samples"), 29544)
            self.assertEqual(total(rows, "written"), 29544 - 48)
            self.assertEqual(int(rows[0]["unwritten"]), 48)
            self.assertEqual(total(rows, "fused_delta" if fma else "compat_delta"), 0)
            self.assertEqual(total(rows, "compat_delta" if fma else "fused_delta"), 154)
            self.assertEqual(total(rows[:2], "samples"), 22776)
            self.assertEqual(total(rows[:2], "rational_delta"), 0)


class TracksAndPlanes(unittest.TestCase):
    def test_normalized_presentation(self):
        data = keyed("p25-player", "input_ctts cra clock split")
        self.assertEqual(data.keys(), set(product(
            "01", ("color", "alpha"), ("variable", "constant"), ("flat", "duration", "sync", "joint"))))
        for (ctts, cra, clock, _), r in data.items():
            starts = ("85", "42") if clock == "variable" else ("80", "40")
            if cra == "alpha":
                starts = starts[::-1]
            self.assertEqual((r["media_start"], r["alpha_start"]), starts)
            self.assertEqual((r["input_color"], r["input_alpha"]), starts if ctts == "0" else ("0", "0"))
            self.assertEqual((r["ctts"], r["sequential"], r["seeks"], r["resumed"], r["table_exact"]),
                             ("0", "14", "28", "13", "28"))
            self.assertEqual((r["upstream_status"], r["upstream_frames"]), ("2/0", "0"))
            self.assertEqual((r["rust_status"], r["rust_color"], r["rust_alpha"], r["rust_duration"],
                              r["rust_tail"]), ("13/0", "14", "14", "14", "1"))
            for name in ("ffmpeg", "ffmpeg_alpha", "gst"):
                self.assertEqual(r[name + "_pts_pixels"], "14")
                self.assertEqual(r[name + "_duration"], "4" if clock == "variable" else "14")
                self.assertEqual((r[name + "_min_ms"], r[name + "_max_ms"]), ("0", "0"))

    def test_timebases_keep_vui_separate_from_movie_clock(self):
        rows = table("p25-timebase")
        self.assertEqual(len(rows), 144)
        self.assertEqual(total(rows, "same"), 96)
        for r in rows:
            hz, first, step, frame = map(int, (r[k] for k in ("timescale", "first", "step", "frame")))
            self.assertEqual(int(r["duration"]), first + frame * step)
            self.assertEqual(int(r["pts"]), first * frame + step * (frame * (frame - 1) // 2))
            self.assertEqual(r["upstream_vui"], f"{first}/{hz}")
            self.assertEqual(r["rust_vui"], f"{hz}/{first}")
            self.assertEqual(r["control_vui"], r["rust_vui"])
            self.assertEqual(int(r["same"]), int(r["rust_sha256"] == r["upstream_sha256"]))
            self.assertEqual(r["rust_sha256"], r["control_sha256"])
            self.assertEqual(r["rate_control_match"], "1")
            if r["lossless"] == "1":
                self.assertEqual((r["same"], r["exact"]), ("1", "1"))

    def test_htj2k_component_bounds_and_phase(self):
        data = table("p25-phase")
        self.assertEqual(counts(data, "discard"), dict.fromkeys("0123", 96))
        full = [r for r in data if r["discard"] == "0"]
        self.assertEqual(counts(full, "rust_ffmpeg"), {"exact": 31, "unverified": 35, "phased": 30})
        self.assertEqual(counts(full, "upstream_openjpeg"), {"exact": 81, "decode 7/0": 15})
        for r in data:
            kind, _, precision = r["format"].partition("p")
            bits = int(precision or 8)
            w, h, x, y, drop = (int(r[f]) for f in ("width", "height", "x", "y", "discard"))
            sx = 2 if kind in ("I420", "I422") else 1
            sy = 2 if kind == "I420" else 1
            phase = bool(x % sx or y % sy)
            self.assertEqual(bool(int(r["source_phase"])), phase)
            components, size = [], 0
            for dx, dy in [(1, 1)] + ([(sx, sy)] * 2 if kind != "I400" else []):
                dx, dy = dx << drop, dy << drop
                # First sample on or beyond each inclusive origin, last strictly before the end.
                cx, cy = -(-x // dx), -(-y // dy)
                cw, ch = (x + w - 1) // dx + 1 - cx, (y + h - 1) // dy + 1 - cy
                size += cw * ch * ((bits + 7) // 8)
                components.append(f"{cx}+{cy}:{cw}x{ch}.{bits}")
            self.assertEqual(r["components"], ",".join(components))
            self.assertEqual(int(r["bytes"]), size)
            self.assertEqual((r["openjph"], r["openjpeg"]), ("exact", "exact"))
            if drop == 0:
                self.assertEqual(r["rust_dense"], "phased" if phase else "exact")
                self.assertEqual((r["low"], r["high"]), ("0", "0"))

    def test_recompute_player_reports_from_individual_observations(self):
        scripts = DIR.parents[1] / "benchmarks/sequence/p232"
        for name in ("tail", "negotiation", "caps"):
            with self.subTest(name=name):
                args = ["--controls", DIR.parent / "p24"] if name == "tail" else []
                subprocess.run([sys.executable, "-B", scripts / f"{name}_report.py", DIR, "--check", *args],
                               check=True, stdout=subprocess.PIPE)

    def test_player_negotiation_and_closure_are_independent(self):
        tail = table("gst-tail-summary")
        self.assertEqual([total(tail, f) for f in
                          ("trials", "match", "different-time", "different-size", "no-output", "timeout")],
                         [1824, 1564, 96, 94, 22, 48])
        rows = table("gst-negotiation-summary")
        self.assertEqual(total(rows, "packet"), 276)
        cases = [r for r in rows if r["target_ms"] == "160"]
        self.assertEqual([total(cases, f) for f in
                          ("trials", "stale_caps", "different-size", "next_240", "different-duration",
                           "match", "pair", "pair_closed")], [108, 49, 36, 13, 23, 36, 108, 108])
        for host in (*ARCHES, "local"):
            detail = table("gst-negotiation-" + host)
            self.assertEqual(len(detail), 92)
            for r in detail:
                self.assertEqual(r["demux_packet"], r["expected_packet"])
                if r["target_ms"] == "160":
                    stale = r["expected_config"] != r["demux_config"]
                    self.assertEqual(stale, r["observed"] in ("different-time", "different-size"))
                    if r["observed"] == "different-time":
                        self.assertEqual(r["actual_ms"], "240")
                    self.assertEqual((r["replay"], r["replay_closed"]), ("match match", "1"))


class Inventories(unittest.TestCase):
    def test_old_verdicts_are_a_snapshot(self):
        self.assertEqual(digest("baseline"), "a69297fa786392180f3897d24b2a2608043c430ef17d79ed79916650ea1d568e")
        before = index(table("baseline"), "编号")
        after = index(table("../feature-audit"), "编号")
        self.assertEqual(before.keys(), after.keys())
        self.assertEqual(len(before), 145)
        self.assertEqual(counts(before.values(), "验证状态"), {"已验证": 127, "差异复现": 18})
        for key, was in before.items():
            row = after[key]
            self.assertEqual((row["条目"], row["P25.0 实现"], row["P25.0 验证"]),
                             (was["条目"], was["实现状态"], was["验证状态"]))
            if was["验证状态"] == "差异复现":
                self.assertIn("docs/p25/", row["验证依据"])

    def test_conditional_abi_by_visibility_and_linkage(self):
        variants = table("p25-headers")
        self.assertEqual(len(index(variants, "link", "experimental", "symbol")), 126)
        for link, flag in product(("shared", "static", "public"), "01"):
            rows = [r for r in variants if (r["link"], r["experimental"]) == (link, flag)]
            self.assertEqual(len(rows), 21)
            self.assertEqual(counts(rows, "stable"), {"466": 21})
            self.assertTrue(all(r["upstream"] == r["rust"] for r in rows))
            actual = counts(rows, "rust")
            self.assertEqual(actual["FUNC"], (4 if link == "shared" else 18) if flag == "1" else 0)
            self.assertEqual(actual["OBJECT:16"], 0 if link == "shared" else 3)
        apis = table("../compatibility/api")
        special = [r for r in apis if r["类别"] in ("实验函数", "扩展声明")]
        self.assertEqual(len(apis) - len(special), 466)
        self.assertEqual({r["条目"] for r in special}, {r["symbol"] for r in variants})
        self.assertEqual(counts(special, "验证状态"), {"已验证": 21})

    def test_pyramid_pre_save_grid_and_pair_of_readers(self):
        rows = keyed("p25-pyramid", "link codec mode unified writer")
        self.assertEqual(len(rows), 80)
        for (link, codec, mode, unified, writer), r in rows.items():
            failed = writer == "libheif" and mode in ("1", "3")
            self.assertEqual(r["result"], "zero-before-save" if failed else "written")
            if failed:
                self.assertFalse(r["layers"] or r["sha256"])
                continue
            self.assertEqual((int(r["layers"]), int(r["bytes"])), (3, 193536))
            reference = rows[link, codec, mode, unified, "rust"]
            self.assertEqual(r["sha256"], reference["sha256"])

    def test_camera_preserves_reference_asymmetry(self):
        cases = keyed("p25-camera", "link codec case writer reader")
        self.assertEqual(len(cases), 64)
        for (_, _, number, _, _), r in cases.items():
            ref = cases["public", "heic", number, "libheif", "libheif"]
            for field in ("fx", "fy", "cx", "cy", "skew"):
                self.assertEqual(ref[field], r[field])
            self.assertEqual({r[k] for k in ("rotation", "position", "world")}, {"exact"})
            if number == "1":
                self.assertEqual((float(r["fx"]), float(r["fy"])), (160, 192 * 96 / 128))

    def test_disabled_does_not_inflate_active_test_count(self):
        cases = keyed("p25-disabled", "line provider pixels")
        self.assertEqual(cases.keys(), set(product(("87", "96"), ("rust", "libheif"),
                                                   ("zero", "maximum", "gradient"))))
        for r in cases.values():
            self.assertEqual((r["result"], r["width"], r["height"], r["depth"], r["chroma"]),
                             ("ok", "256", "256", "10", "RRGGBB_BE"))
        tests = table("../compatibility/test-cases")
        self.assertEqual(counts(tests, "验证状态"), {"已验证": 546, "上游停用": 2})

    def test_configuration_decisions_cover_only_the_frozen_keys(self):
        review = keyed("config-review", "模块 条目")
        self.assertEqual(len(review), 186)
        before = keyed("config-baseline", "module name")
        current = keyed("../compatibility/config", "模块 条目")
        self.assertEqual(review.keys(), before.keys())
        self.assertEqual(len(current), 249)
        for item in configs():
            key = item["模块"], item["条目"]
            row, live = review[key], current[key]
            self.assertEqual({k: row[k] for k in item}, item)
            self.assertEqual((row["上游位置"], row["旧实现"], row["旧验证"]),
                             (before[key]["origin"], before[key]["implementation"], before[key]["verification"]))
            self.assertEqual((row["实现状态"], row["验证状态"], row["全部依据"]),
                             (live["实现状态"], live["验证状态"], live["本仓库证据"]))
            self.assertTrue(set(row["本期依据"].split()) <= set(row["全部依据"].split()))
            self.assertGreater(len(row["全部依据"].split()), 1)
        self.assertEqual(Counter((r["实现状态"], r["验证状态"]) for r in review.values()), {
            ("已实现", "已验证"): 95, ("已实现", "局部验证"): 32, ("已实现", "差异复现"): 20,
            ("部分实现", "局部验证"): 33, ("未实现", "差异复现"): 5, ("未实现", "上游停用"): 1,
        })

    def test_missing_duplicate_and_replaced_configuration(self):
        lines = DECISIONS.read_text(encoding="utf-8").splitlines()
        with TemporaryDirectory() as temp:
            scratch = Path(temp) / "changed.tsv"
            for data in (lines[:-1], lines + [lines[1]], lines[:-1] + ["unknown\t" + lines[-1]]):
                scratch.write_text("\n".join(data) + "\n", encoding="utf-8")
                with self.assertRaises(ValueError):
                    list(configs(scratch))

    def test_defaults_and_encoder_parameters(self):
        defaults = keyed("p25-defaults", "module name")
        self.assertEqual(len(defaults), 56)
        diffs = [k for k, r in defaults.items() if r["libheif"] != r["rust"]]
        self.assertEqual(diffs, [("heif_color_conversion_options", "preferred_chroma_downsampling_algorithm")])
        self.assertTrue(all(r["libheif"] == r["rust_without_sharp"] for r in defaults.values()))
        params = table("p25-parameters")
        self.assertEqual(counts(params, "comparison"), {"equal": 324})
        self.assertEqual(counts(params, "encoder"), {"x265": 119, "aom": 199, "-": 6})


class NativeReplays(unittest.TestCase):
    def test_summary_reproduces_each_host_file(self):
        pair = keyed("p25-pair", "panel")
        self.assertEqual(len(pair), 20)
        self.assertEqual(total(pair.values(), "rows_per_host"), 3128)
        adjustments = {"parameters": 7, "build": 2}
        for (panel,), row in pair.items():
            name = f"p25-{panel}"
            expected = int(row["rows_per_host"])
            source = table(name)
            self.assertEqual(len(source), expected)
            self.assertEqual(int(row["identical_rows"]), expected)
            for arch in ARCHES:
                saved = name + ("-" + arch if panel in adjustments else "")
                self.assertEqual(digest(saved), row[arch + "_sha256"], (name, arch))
                self.assertEqual(len(table(saved)), expected)
                self.assertEqual(int(row[arch + "_vs_local"]), adjustments.get(panel, 0))
        for name, panels, rows in (("p22-pair", 11, 296), ("p23-pair", 70, 10252),
                                   ("p24-pair", 30, 4717), ("p25-native", 19, 2744)):
            recorded = keyed(name, "panel")
            self.assertEqual((len(recorded), total(recorded.values(), "rows_per_host")), (panels, rows))
        self.assertEqual(keyed("p25-native", "panel"), {k: r for k, r in pair.items() if k != ("phase",)})

    def test_installed_clients_use_each_provider_and_a_constant_reference(self):
        names = "package options decoder_sha256"
        checks = keyed("installed", names)
        cases = keyed("installed-public", "decoder_sha256")
        self.assertEqual(len(cases), 2)
        edits = keyed("installed-edits", "decoder_sha256")
        self.assertEqual(cases.keys(), edits.keys())
        for key, edit in edits.items():
            self.assertEqual(edit["reference_decoder"], cases[key]["reference_decoder"])
            self.assertEqual([int(edit[k]) for k in ("files", "switch", "reselect", "read_errors")],
                             [357, 14, 339, 4])
            self.assertEqual(edit["public_edit_sha256"], digest("p25-public-edit"))
        reference, = {row["reference_decoder"] for row in cases.values()}
        self.assertIn((reference,), cases)
        self.assertEqual(len(counts(cases.values(), "public_write_sha256")), 1)
        self.assertEqual(set(checks), set(product(("libheif", "libheif-static"), ("on", "off"),
                                                  (k[0] for k in cases))))
        for row in cases.values():
            self.assertEqual([int(row[c]) for c in ("files", "copy", "brand")], [357, 353, 353])
        for (_, flag, _), r in checks.items():
            self.assertEqual((r["arch"], r["collections"]), ("x86_64", "4"))
            self.assertEqual((r["axis_symbols"], r["indexed_tiles"]),
                             ("3", "120") if flag == "on" else ("0", "0"))
            self.assertIn("9/5000" if flag == "on" else "4/0", r["write_status"])

    def test_rust_clients_and_test_identity_from_previous_round(self):
        for stem, expected in (("records", 359), ("enums", 152)):
            previous, now = (keyed(prefix + stem, "path") for prefix in ("../p24/", ""))
            self.assertEqual(len(now), expected)
            self.assertEqual(now.keys(), previous.keys())
            for key, item in now.items():
                self.assertEqual(item["p24"], "compiled")
                self.assertEqual(item["candidate"], "compiled")
                self.assertEqual({k: v for k, v in item.items() if k != "p24"}, previous[key])
        fields = "crate harness test"
        tests = keyed("rust-tests", fields)
        previous = keyed("../p24/rust-tests", fields)
        self.assertEqual(len(tests), 1680)
        self.assertEqual({k: tests[k] for k in previous}, previous)
        for arch, regular in zip(ARCHES, (1589, 1594)):
            conditional = keyed("conditional-" + arch, fields)
            self.assertEqual(len(conditional), 79)
            self.assertEqual(counts(conditional.values(), "result"), {"ok": 79})
            self.assertEqual({k: r["group"] for k, r in conditional.items()},
                             {k: t[arch] for k, t in tests.items() if t[arch] not in ("regular", "")})
            self.assertEqual(counts(tests.values(), arch)["regular"], regular)
        self.assertEqual(sum(all(r[a] for a in ARCHES) for r in tests.values()), 1661)


class Candidate(unittest.TestCase):
    def test_single_revision_and_artifact_provenance(self):
        runs = keyed("workflows", "purpose")
        by_id = index(runs.values(), "run_id")
        revision, = counts(runs.values(), "revision")
        tree, = counts(runs.values(), "crates_tree")
        self.assertRegex(revision, r"^[0-9a-f]{40}$")
        self.assertRegex(tree, r"^[0-9a-f]{40}$")
        for doc in ("p25.zh-CN.md", "upgrading-0.3.md"):
            self.assertIn(revision, (DIR.parent / doc).read_text(encoding="utf-8"))
        amounts = {"ci": 0, "linux": 12, "desktop-sdk": 2, "linux-sdk": 4, "arm-codecs": 7,
                   "colour": 8, "android": 2, "ios": 2, "offline-sdk": 5, "browser": 1, "portable": 1,
                   "player": 2, "desktop-control": 2, "linux-repeat": 2, "desktop-repeat": 2}
        self.assertEqual({k[0] for k in runs}, set(amounts))
        for (purpose,), run in runs.items():
            self.assertEqual(run["trigger"], "push" if purpose == "ci" else "workflow_dispatch")
            self.assertEqual(run["conclusion"], "success")
            self.assertGreater(int(run["jobs_passed"]), 0)
            self.assertLessEqual(run["started_utc"], run["completed_utc"])
            self.assertGreater(int(run["attempt"]), 0)
        artifacts = keyed("artifacts", "run_id artifact")
        index(artifacts.values(), "id")
        self.assertEqual(Counter(by_id[run,]["purpose"] for run, _ in artifacts), Counter(amounts))
        receipts = keyed("mobile-receipts", "platform")
        for (run, name), r in artifacts.items():
            owner = by_id[run,]["purpose"]
            self.assertGreater(int(r["bytes"]), 0)
            self.assertRegex(r["sha256"], r"^[0-9a-f]{64}$")
            if owner in ("android", "ios") and name == "mobile-" + owner + "-candidate":
                self.assertIn((run, "mobile-" + owner + "-audit"), artifacts)
                receipt = receipts[owner,]
                self.assertEqual(r["digest_source"], "hosted")
                self.assertEqual((receipt["artifact_sha256"], receipt["bytes"]), (r["sha256"], r["bytes"]))
                self.assertEqual(receipt["packages"], "2" if owner == "ios" else "1")
            else:
                self.assertEqual(r["digest_source"], "checked")
        for name in ("mobile-receipts", "sdks", "sdk-control", "sdk-repeat", "sdk-linux", "default-sdk", "offline"):
            self.assertEqual(set(counts(table(name), "commit")), {revision})

    def test_decoder_configuration_experiment_has_independent_provenance(self):
        runs = keyed("caps-run", "arch")
        self.assertEqual(set(runs), {(a,) for a in ARCHES})
        run, = counts(runs.values(), "run_id")
        self.assertNotIn(run, counts(table("workflows"), "run_id"))
        main = keyed("workflows", "purpose")["player",]
        for (arch,), r in runs.items():
            self.assertEqual(r["candidate"], main["revision"])
            self.assertNotEqual(r["revision"], main["revision"])
            self.assertEqual(r["crates_tree"], main["crates_tree"])
            self.assertEqual((r["workflow"], r["conclusion"], r["artifact"]),
                             (main["workflow"], "success", "player-" + arch))
            self.assertRegex(r["sha256"], r"^[0-9a-f]{64}$")
            self.assertGreater(int(r["bytes"]), 0)
            for stem, field in (("gst-caps", "caps_control"), ("gst-negotiation-control", "negotiation"),
                                ("gst-tail-control", "tail")):
                self.assertEqual(digest(stem + "-" + arch), r[field + "_sha256"])
        retry = keyed("gst-control-summary", "host experiment")
        self.assertEqual(set(retry), set(product(ARCHES, ("tail", "negotiation"))))
        for (_, mode), row in retry.items():
            self.assertEqual(int(row["trials"]), 608 if mode == "tail" else 92)
        stats = keyed("gst-caps-summary", "host provider target_ms packets")
        self.assertEqual(set(stats), set(product((*ARCHES, "local"), ("libde265", "libde265-rs"),
                                                 ("80", "160"), ("2", "4"))))
        for (_, provider, ms, packets), row in stats.items():
            self.assertEqual((row["current"], row["match"]), ("2", "0"))
            native = provider == "libde265"
            self.assertEqual(int(row["different-size"]), 2 * native)
            self.assertEqual(int(row["different-time"]), 2 * (not native and packets == "4"))
            self.assertEqual(int(row["no-output"]), 2 * (not native and packets == "2"))
            self.assertEqual(int(row["observed_previous"]), 2 * (ms == "160"))
            self.assertEqual(int(row["same_as_seek"]), 2 * (ms == "160" and (native or packets == "4")))

    def test_trace_run_cannot_replace_the_earlier_reports(self):
        rows = keyed("trace-run", "arch")
        original = keyed("caps-run", "arch")
        self.assertEqual(set(rows), {(a,) for a in ARCHES})
        run, = counts(rows.values(), "run_id")
        self.assertNotIn(run, counts(table("workflows"), "run_id"))
        for (arch,), r in rows.items():
            first = original[arch,]
            self.assertEqual(r["conclusion"], "success")
            for field in ("workflow", "arch", "artifact", "crates_tree", "candidate"):
                self.assertEqual(r[field], first[field])
            for field in ("run_id", "id", "revision", "sha256"):
                self.assertNotEqual(r[field], first[field])
            for field, stem in (("caps_control", "caps-trace"), ("tail", "tail-trace"),
                                ("negotiation", "negotiation-trace"), ("trace80", "entry-80")):
                self.assertEqual(r[field + "_sha256"], digest(f"gst-{stem}-{arch}"))
        totals = keyed("gst-entry-80-summary", "host provider pad_probes")
        self.assertEqual(set(totals), set(product((*ARCHES, "local"), ("libde265", "libde265-rs"), "01")))
        for (host, provider, pads), r in totals.items():
            obs = [o for o in table("gst-entry-80-" + host)
                   if o["provider"] == provider and o["pad_probes"] == pads]
            self.assertEqual({int(o["trial"]) for o in obs}, set(range(1, 33)))
            self.assertEqual(len(obs), int(r["trials"]))
            for value in ("match", "no-output"):
                self.assertEqual(counts(obs, "observed")[value], int(r[value]))
            for field in ("before_map_error", "before_short_buffer", "after_map_error",
                          "after_short_buffer", "closed"):
                self.assertEqual(total(obs, field), int(r[field]))
            if not int(pads):
                self.assertFalse(any(o["demux_config"] for o in obs))
            failed = [o for o in obs if o["observed"] == "no-output"]
            missing = (3 if pads == "0" else 1) if (host, provider) == ("local", "libde265") else 0
            self.assertEqual(len(failed), missing)
            self.assertEqual(int(r["miss_with_map_error"]), missing)
            for o in obs:
                # Distinguish messages received after sampling from a failure to deliver.
                self.assertEqual((o["phase"], o["closed"], o["after_short_buffer"], o["after_map_error"]),
                                 ("done", "1", "0", "0"))
                expect_error = str(int(o["observed"] == "no-output"))
                self.assertEqual((o["before_short_buffer"], o["before_map_error"]), (expect_error,) * 2)
            for column in ("correct_demux", "to_decoder", "from_decoder"):
                expected = 32 - (missing if column == "from_decoder" else 0)
                self.assertEqual(int(r[column]), expected if int(pads) else 0)
            if failed and int(pads):
                case, = failed
                self.assertEqual((case["trial"], case["demux_config"]), ("4", "6bc453515a17"))
                self.assertEqual(case["demux_packet"], case["decoder-sink_packet"])
                self.assertIn("80", case["decoder-sink_pts"].split())
                self.assertEqual(case["decoder-src_pts"], "")
        self.assertEqual(total(totals.values(), "closed"), 384)
        repeat = keyed("gst-trace-summary", "host experiment")
        self.assertEqual(set(repeat), set(product(ARCHES, ("tail", "negotiation"))))
        for (_, mode), r in repeat.items():
            self.assertEqual(int(r["trials"]), 608 if mode == "tail" else 92)

    def test_first_linux_failure_remains_a_failure(self):
        first = keyed("linux-first", "artifact")
        self.assertEqual(set(first), {(f"{prefix}-{arch}",) for arch in ARCHES
                                     for prefix in ("reports", "candidate", "provisional")})
        index(first.values(), "id")
        run, = counts(first.values(), "run_id")
        release = keyed("workflows", "purpose")["linux",]
        self.assertNotIn(run, counts(table("workflows"), "run_id"))
        self.assertEqual(len(counts(first.values(), "failed_job")), 1)
        for r in first.values():
            self.assertEqual((r["revision"], r["workflow"]), (release["revision"], release["workflow"]))
            self.assertEqual((r["conclusion"], r["successful_jobs"]), ("failure", "4"))
            self.assertRegex(r["sha256"], r"^[0-9a-f]{64}$")
            self.assertGreater(int(r["bytes"]), 0)
        baseline = keyed("../p23/linux", "panel")
        panels = keyed("linux-first-p23", "arch panel")
        self.assertEqual(set(panels), {(a, p) for a in ARCHES for p, in baseline})
        for (arch, panel), row in panels.items():
            original = baseline[panel,]
            self.assertEqual(row["rows"], original["rows_per_host"])
            match = row["normalized_sha256"] == original["normalized_sha256"]
            self.assertEqual(row["matches"], str(int(match)))
            self.assertEqual(not match, (arch, panel) == ("x86_64", "p232-entry"))
        for arch in ARCHES:
            self.assertEqual(panels[arch, "p232-players"]["sha256"], digest("../p23/p232-players"))
            archived = "../p24/gst-preflight-x86_64" if arch == "x86_64" else "../p23/p232-entry"
            self.assertEqual(panels[arch, "p232-entry"]["sha256"], digest(archived))
        before = keyed("../p23/p232-entry", "file target_ms")
        observed = keyed("../p24/gst-preflight-x86_64", "file target_ms")
        self.assertEqual(observed.keys(), before.keys())
        changes = {(file, ms, k): (r[k], observed[file, ms][k]) for (file, ms), r in before.items()
                   for k in r if r[k] != observed[file, ms][k]}
        detail = keyed("linux-first-differences", "file target_ms field")
        self.assertEqual(changes, {key: (r["reference"], r["first"]) for key, r in detail.items()})
        self.assertEqual(counts(detail.values(), "arch"), {"x86_64": 5})
        self.assertEqual(counts(detail.values(), "field"),
                         {k: 1 for k in ("gst", "gst_ms", "gst_duration_ms", "gst_sha256", "gst_raw_ms")})
        self.assertEqual(changes["switches-stsd-flat.mp4", "80", "gst"], ("match", "no-output"))
        cold = keyed("gst-entry-first", "arch file trial")
        names = {"switch.mov", "switches-stsd-flat.mp4", "switches-hvc1-flat.mp4", "switches-hev1-flat.mp4"}
        self.assertEqual(set(cold), set(product(ARCHES, names, map(str, range(1, 17)))))
        frame = before["switches-stsd-flat.mp4", "80"]["reference_sha256"]
        for (_, file, _), r in cold.items():
            self.assertEqual((r["target_ms"], r["direct_frames"], r["libde265"]), ("80", "64", "1.1.3"))
            self.assertEqual((r["gst"], r["gst_sha256"]),
                             ("timeout", "") if file == "switch.mov" else ("match", frame))

    def test_sdk_archives_and_stable_symbols(self):
        form = "platform arch form"
        sdks = keyed("sdks", form)
        targets = [("linux", a) for a in ARCHES] + [("android", a) for a in ARCHES] + [
            ("macos", "arm64"), ("windows", "x86_64"), ("ios", "arm64"),
            ("ios-sim", "arm64"), ("ios-sim", "x86_64")]
        wanted = {(*k, f) for k, f in product(targets, ("static", "shared"))}
        self.assertEqual(set(sdks), wanted | {("macos", "arm64", "framework")})
        self.assertEqual(len(counts(sdks.values(), "package_sha256")), 7)
        for kind in ("sdks", "sdk-control", "sdk-repeat"):
            entries = keyed(kind, form)
            if kind != "sdks":
                self.assertEqual(set(entries), {k for k in sdks if k[0] in ("windows", "macos")})
            for k, r in entries.items():
                extra = k[0] in ("linux", "macos", "windows") and k[2] == "static"
                self.assertEqual((r["functions"], r["objects"]), ("465", "4" if extra else "1"))
                self.assertGreater(int(r["bytes"]), 0)
                for col in ("sha256", "package_sha256"):
                    self.assertRegex(r[col], "^[0-9a-f]{64}$")
                for col in ("link_codecs", "on_demand"):
                    self.assertEqual(r[col], sdks[k][col])
                    if k[0].startswith(("ios", "android")):
                        self.assertEqual(r[col], "none")
        apple = keyed("apple", form)
        self.assertEqual(set(apple), {k for k in sdks if k[0].startswith("ios")})
        for k, r in apple.items():
            self.assertEqual((r["sha256"], r["untagged_asm"]), (sdks[k]["sha256"], "0"))
            self.assertEqual(int(r["objects"]), int(r["tagged_ios14"]) + int(r["legacy_ios10"]))
        self.assertEqual(table("mobile"), table("../p23/mobile"))

    def test_second_native_installation_and_relocated_sdk(self):
        sdks = keyed("sdks", "platform arch form")
        libraries = keyed("sdk-linux", "arch")
        native = keyed("linux-rebuilds", "phase arch")
        builds = keyed("workflows", "purpose")
        archives = keyed("artifacts", "run_id artifact")
        self.assertEqual(set(native), set(product(("first", "repeat"), ARCHES)))
        for a in ARCHES:
            left, right = (native[p, a] for p in ("first", "repeat"))
            for record, name in ((left, "linux"), (right, "linux-repeat")):
                run = builds[name,]
                self.assertEqual((record["run_id"], record["revision"]), (run["run_id"], run["revision"]))
                self.assertEqual((record["artifact"], record["files"]), ("candidate-" + a, "47"))
                item = archives[run["run_id"], record["artifact"]]
                self.assertEqual((record["bytes"], record["sha256"]), (item["bytes"], item["sha256"]))
            for col in ("package_sha256", "package_bytes", "shared_sha256", "static_sha256"):
                self.assertEqual(left[col], right[col], (a, col))
            sdk = libraries[a,]
            self.assertEqual(keyed("offline", "arch")[a,]["stable_exports"], "466")
            self.assertEqual(sdk["decoder_sha256"], keyed("default-sdk", "arch")[a,]["decoder"])
            for f in ("shared", "static"):
                self.assertEqual(sdks["linux", a, f]["sha256"], sdk[f + "_sha256"])
            for col, name in (("public", "sdk-rust"), ("frames", "../c-sequences-public"),
                              ("wide", "sdk-wide"), ("static_sequences", "sdk-static")):
                self.assertEqual(sdk[col + "_sha256"], digest(name))
        for name in ("sdk-rust", "sdk-wide", "sdk-static"):
            self.assertEqual(digest(name), digest("../p24/" + name))

    def test_desktop_repeat_and_different_sdk(self):
        for name, control in (("desktop-repeat", "sdk-repeat"), ("desktop-rebuilds", "sdk-control")):
            rows = keyed(name, "build platform form")
            variants = keyed(control, "platform form")
            self.assertEqual(set(rows), {(label, *k) for label in ("first", "second") for k in variants})
            first = keyed("sdks", "platform form arch")
            installs = {(p, f): r for (p, f, _), r in first.items() if p in ("windows", "macos")}
            self.assertEqual(set(installs), set(variants))
            for platform, form in variants:
                a, b = (rows[v, platform, form] for v in ("first", "second"))
                for item, source in ((a, installs), (b, variants)):
                    ref = source[platform, form]
                    self.assertEqual((item["bytes"], item["sha256"]), (ref["bytes"], ref["sha256"]))
                if (platform, form) == ("windows", "shared"):
                    for col in ("code_sha256", "pe_remainder_sha256"):
                        self.assertRegex(a[col], "^[0-9a-f]{64}$")
                        self.assertEqual(a[col], b[col])
                    for item in (a, b):
                        self.assertEqual(len(item["pe_metadata"].split()), 3)
                elif platform == "windows" or name == "desktop-repeat":
                    self.assertEqual(a["sha256"], b["sha256"])
                elif form in ("shared", "framework"):
                    for col in ("compiler", "sdk", "code_sha256"):
                        self.assertNotEqual(a[col], b[col])


class SupportingEvidence(unittest.TestCase):
    def test_hosted_reconciliation_and_archive_paths(self):
        panels = keyed("summaries", "artifact table")
        self.assertEqual(counts(panels.values(), "artifact"),
                         {"linux-summary": 26, "p219-summary": 17, "p22-summary": 1,
                          "p23-summary": 1, "p24-summary": 1, "p25-native": 5})
        for (owner, name), row in panels.items():
            self.assertGreater(int(row["rows"]), 0)
            self.assertRegex(row["sha256"], "^[0-9a-f]{64}$")
            if owner == "p25-native" or name in ("p22-pair.csv", "p23-pair.csv", "p24-pair.csv") or (
                    name == "regression.csv" and owner == "p219-summary"):
                self.assertEqual(digest(Path(name).stem), row["sha256"])
        extra = keyed("supplemental", "table")
        self.assertEqual(len(extra), 35)
        for (name,), row in extra.items():
            src = Path(row["path"])
            self.assertIn(src.parent.as_posix(), ("p24", "p25"))
            self.assertEqual(src.name, name)
            self.assertEqual(digest("../p24/" + src.stem), row["p24_sha256"])
            self.assertEqual(digest("../" + str(src.with_suffix(""))), row["sha256"])
            self.assertEqual(len(read(DIR.parent / src)), int(row["rows"]))
            same = row["p24_sha256"] == row["sha256"]
            self.assertEqual(int(row["same_as_p24"]), int(same))
            if not same:
                self.assertEqual(src.parent.as_posix(), "p25")

    def test_reference_and_platform_differences_stay_separate(self):
        public = keyed("public", "arch codec")
        self.assertEqual(set(public), set(product(ARCHES, ("AVIF", "HEIC"))))
        cols = "files exact both_rejected only_rust only_original frames functions objects".split()
        for (arch, codec), row in public.items():
            expected = [106, 103, 3, 0, 0, 24] if codec == "HEIC" else [251, 247, 3, 1, 0, 95]
            self.assertEqual([int(row[k]) for k in cols], expected + [465, 1])
        cases = keyed("platform-comparison", "phase panel")
        changes = keyed("platform-differences", "phase panel row_key field")
        self.assertEqual(len(cases), 111)
        self.assertEqual(len(changes), total(cases.values(), "differing_fields"))
        for (phase, panel), item in cases.items():
            keys = [k for k in changes if k[:2] == (phase, panel)]
            self.assertEqual(len(keys), int(item["differing_fields"]))
            self.assertEqual(len({k[2] for k in keys}), int(item["different"]))
            self.assertEqual(int(item["rows"]), int(item["different"]) + int(item["identical"]))
            for key in keys:
                self.assertNotEqual(changes[key]["x86_64"], changes[key]["aarch64"])
        self.assertEqual(digest("vvc-toolchains"), digest("../p23/vvc"))
        self.assertEqual(digest("p24-browser"), digest("../p24/p24-browser"))

    def test_desktop_symbol_tables_match_the_new_clients(self):
        calls = keyed("desktop", "target")
        keys = {"linux-x86_64", "linux-aarch64", "macos-arm64", "windows-gnu", "windows-msvc"}
        self.assertEqual({k[0] for k in calls}, keys)
        for (target,), counts_by_host in calls.items():
            self.assertEqual([int(counts_by_host[k]) for k in ("functions", "sessions", "rust", "upstream")],
                             [465, 118, 13941, 13941])
            for phase in ("direct", "sessions"):
                path = "../p24/p24-" + phase + "-" + target
                self.assertEqual(counts_by_host[phase + "_sha256"], digest(path))

    def test_reruns_do_not_erase_intermittent_results(self):
        key = "test host provider file mode target_ms trial field"
        delta = keyed("gst-repeats", key)
        source = {}
        for kind, arch in product(("tail", "negotiation"), ARCHES):
            for r in table(f"gst-{kind}-{arch}"):
                ref = (kind, arch, *(r.get(k, "") for k in key.split()[2:-1]))
                self.assertNotIn(ref, source)
                source[ref] = r
        for k, r in delta.items():
            self.assertEqual(r["candidate_value"], source[k[:-1]][k[-1]])
            self.assertNotEqual(r["trial_value"], r["candidate_value"])
        self.assertEqual({(r["file"], r["target_ms"], r["trial_value"], r["candidate_value"])
                          for r in delta.values() if r["field"] == "observed"},
                         {("switch.mov", "80", "match", "no-output"), ("switch.mov", "120", "no-output", "match")})
        groups = "host provider file target_ms"
        before, now = (keyed("gst-negotiation-" + suffix, groups) for suffix in ("trial", "summary"))
        self.assertEqual(before.keys(), now.keys())
        self.assertEqual({k for k in before if before[k] != now[k]},
                         {("x86_64", "libde265", "switch.mov", t) for t in ("80", "120")})
        launches = keyed("android-lifecycle", "phase aar")
        self.assertEqual(set(launches), set(product(("trial", "candidate"), ("0.2.0", "0.3.0"))))
        for (branch, aar), row in launches.items():
            repeated = branch == "trial" and aar == "0.3.0"
            self.assertEqual(row["checked"], "2" if repeated else "1")
            self.assertEqual(row["success_marker_once"], "0" if repeated else "1")
            self.assertEqual(row["activity_recreate"], row["reused"])
            self.assertEqual(int(row["reused"]), int(branch == "candidate"))
            for name in ("started", "cancelled", "resumed", "saved", "released", "restarted", "restored"):
                self.assertEqual(row[name], "1")
            if branch == "candidate":
                self.assertEqual(row["run_id"], keyed("workflows", "purpose")["android",]["run_id"])
