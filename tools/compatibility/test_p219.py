# SPDX-License-Identifier: LGPL-3.0-or-later
"""Guard the published P21.5–9 scope and the independently replayed evidence."""
from collections import Counter
import csv
from hashlib import sha256
import io
from itertools import product
import unittest

from catalog import ROOT
from review import direct_calls, p219_audit

DOCS = ROOT / "docs"
HERE = DOCS / "p219"
ARCHES = ("aarch64", "x86_64")
COUNTS = {
    "players": 12, "delayed": 12, "runs": 2, "bindings": 21, "legacy": 26,
    "commands": 28, "plugin_cycles": 2, "devices": 112, "chart": 2,
    "icc_read": 28, "apertures": 9, "colour": 32, "renditions": 4, "direct": 465,
}


def read(name):
    with (HERE / name).open(newline="") as f:
        return list(csv.DictReader(f))


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def original_digest(rows):
    """Invert the arch column added when combining the two native reports."""
    stream = io.StringIO(newline="")
    writer = csv.DictWriter(stream, list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
    return sha256(stream.getvalue().encode()).hexdigest()


class P219(unittest.TestCase):
    def test_review_granularity(self):
        audit = p219_audit()
        self.assertEqual(Counter(r["批次"] for r in audit),
                         {"P21.5": 7, "P21.6": 8, "P21.7": 10, "P21.8": 16, "P21.9": 55})
        self.assertEqual(Counter(r["复核方式"] for r in audit),
                         {"双平台新增对照": 35, "双平台回归": 48, "补充实测": 8, "Rust 专测": 5})
        def key(r):
            return r["模块"], r["条目"]

        current = {key(r): r for r in read("../compatibility/features.csv")}
        original = list(map(key, read("../p21/review.csv")))
        self.assertCountEqual(original, map(key, audit))
        self.assertLessEqual(set(original), current.keys())
        evidence = {(r["panel"], r["file"]) for r in read("regression.csv")}
        for r in audit:
            with self.subTest(feature=key(r)):
                row = current[key(r)]
                self.assertTrue(all(r.values()))
                self.assertEqual(r["上游位置"], row["上游位置"])
                links = row["本仓库证据"].split()
                self.assertIn("docs/p219/review.csv", links)
                path = r["对应报告或仓库路径"]
                if path.startswith(("docs/", "crates/", "benchmarks/", "bindings/")):
                    self.assertIn(path, links)
                    self.assertTrue((ROOT / path).is_file())
                else:
                    for arch in ARCHES:
                        self.assertIn(("reports-" + arch, path), evidence)
                    self.assertIn("docs/p219/regression.csv", links)

    def test_archive_and_combined_panels(self):
        def index(rows):
            pairs = {(r["panel"], r["file"]): r for r in rows}
            self.assertEqual(len(pairs), len(rows))
            return pairs

        before = index(read("../p21/regression.csv"))
        now = index(read("regression.csv"))
        self.assertEqual(len(now), 197)
        self.assertEqual(sum(int(r["rows"]) for r in now.values()), 26700)
        self.assertEqual(Counter(r["comparison"] for r in now.values()),
                         {"identical": 166, "same-pixels": 3, "new": 28})
        for key, old in before.items():
            self.assertEqual(now[key]["rows"], old["rows"])
            if key[1] in {"c-rgb8.csv", "p13-rgb8.csv"}:
                self.assertEqual(now[key]["comparison"], "same-pixels")
            else:
                self.assertEqual(now[key]["sha256"], old["sha256"], key)
        self.assertEqual(original_digest(read("rgb8.csv")), now["linux-summary", "p13-rgb8.csv"]["sha256"])
        for name, count in COUNTS.items():
            combined = read(name + ".csv")
            self.assertEqual(Counter(r["arch"] for r in combined), dict.fromkeys(ARCHES, count))
            for arch in ARCHES:
                entry = now["reports-" + arch, f"p219/{name}.csv"]
                self.assertEqual((entry["comparison"], entry["rows"]), ("new", str(count)))
                part = [{k: v for k, v in r.items() if k != "arch"} for r in combined if r["arch"] == arch]
                self.assertEqual(original_digest(part), entry["sha256"], (arch, name))

    def test_public_and_abi(self):
        inventory = read("../c-abi-rust.csv")
        functions = {r["name"] for r in inventory if r["elf_type"] == "FUNC"}
        self.assertEqual(len(functions), 465)
        self.assertEqual([r["name"] for r in inventory if r["elf_type"] == "OBJECT"], ["heif_error_success"])
        excluded = read("../c-abi-excluded.csv")
        self.assertEqual(Counter((r["kind"], r["module"]) for r in excluded),
                         {("experimental", "experimental"): 4, ("extension", "experimental"): 14,
                          ("extension", "plugin"): 3})
        self.assertEqual({r["name"] for r in excluded if r["module"] == "plugin"},
                         {"heif_error_ok", "heif_error_unsupported_parameter", "heif_error_invalid_parameter_value"})
        self.assertEqual({r["条目"] for r in read("../compatibility/api.csv")},
                         functions | {"heif_error_success"} | {r["name"] for r in excluded})
        calls = direct_calls("p219")
        ordinary = []
        for arch in ARCHES:
            rows = [r for r in calls if r["arch"] == arch]
            self.assertEqual({r["symbol"] for r in rows}, functions)
            optional = 0
            for r in rows:
                common = set(r["rust"].split()) & set(r["upstream"].split())
                if not common:
                    optional += 1
                    self.assertTrue(set(r["rust"].split()) & set(r["upstream_optional"].split()), r["symbol"])
            self.assertEqual(optional, 17)
            ordinary.append({r["symbol"] for r in rows if set(r["rust"].split()) & set(r["upstream"].split())})
        self.assertEqual(ordinary[0], ordinary[1])
        sets = read("public.csv")
        self.assertEqual(len(sets), 4)
        for arch, codec in product(ARCHES, ("AVIF", "HEIC")):
            r, = [row for row in sets if row["arch"] == arch and row["codec"] == codec]
            keys = "files exact both_rejected only_rust only_original frames functions objects".split()
            values = tuple(int(r[k]) for k in keys)
            self.assertEqual(values, (106, 103, 3, 0, 0, 24, 465, 1) if codec == "HEIC"
                             else (251, 247, 3, 1, 0, 95, 465, 1))

    def test_playback_is_not_a_demux_or_fallback_count(self):
        gst = read("gst.csv")
        self.assertEqual(len(gst), 12)
        self.assertEqual(sum(int(r["gst_pts_pixels"]) for r in gst), 104)
        expected = {(r["codec"], r["audio"], r["gap_ms"], r["fill"]): r for r in gst}
        self.assertEqual(len(expected), 12)
        for r in read("players.csv"):
            local = expected[r["codec"], r["audio"], r["gap_ms"], r["fill"]]
            for k in ("frames", "reference_sha256", "duration_ms", "c_planes", "rust_fragment"):
                self.assertEqual(r[k], local[k])
            self.assertEqual(local["gst_pts_pixels"], r["frames"])
        display = read("display.csv")
        self.assertEqual(Counter(r["still"] for r in display), {"wasm": 2, "webcodecs": 1})
        self.assertEqual(len({r["rgba_sha256"] for r in display}), 1)
        self.assertEqual({(r["frames"], r["grows"], r["cancellations"]) for r in display}, {("24", "48", "1")})
        public = read("web-public.csv")
        played = read("web-playback.csv")
        self.assertEqual((len(public), len(played)), (106, 48))
        self.assertEqual({(r["source"], r["path"]) for r in public if r["status"] == "demuxed"},
                         {(r["source"], r["path"]) for r in played})
        self.assertEqual(sum(r["outcome"] == "decoded" for r in played), 40)
        self.assertEqual(sum(r["oracle"] == "exact" for r in played), 39)

    def test_codec_and_rounding_controls(self):
        archived = read("archive.csv")
        self.assertEqual((len(archived), sum(int(r["rows"]) for r in archived)), (28, 1778))
        for row in archived:
            self.assertEqual(digest(DOCS / row["file"]), row["sha256"])
        self.assertEqual(len(read("codecs.csv")), 16)
        conditional = read("conditional-aarch64.csv")
        self.assertEqual((len(conditional), {r["result"] for r in conditional}), (78, {"ok"}))
        for arch in ARCHES:
            planes = read(f"vvc-planes-{arch}.csv")
            self.assertEqual(len(planes), 27)
            self.assertEqual({(r["scalar"], r["ffmpeg"]) for r in planes}, {("exact", "exact")})
            changed = Counter((r["encoder"], r["quality"]) for r in planes if int(r["different"]))
            counts = read(f"vvc-{arch}.csv")
            self.assertEqual(len(counts), 9)
            for r in counts:
                part = [p for p in planes if (p["encoder"], p["quality"]) == (r["encoder"], r["quality"])]
                self.assertEqual({p["plane"] for p in part}, {"Y", "Cb", "Cr"})
                self.assertEqual(sum(int(p["different"]) for p in part), int(r["different_from_default"]))
                self.assertEqual(max(int(p["max_delta"]) for p in part), int(r["max_delta"]))
            self.assertEqual((len(changed), sum(changed.values())), (6, 16) if arch == "aarch64" else (0, 0))
            if arch == "aarch64":
                self.assertEqual({k for k, v in changed.items() if v == 2},
                                 {("uvg266", "default"), ("uvg266", "100")})
            self.assertEqual(len(read(f"x264-{arch}.csv")), 56)
        conversions = read("conversions.csv")
        self.assertEqual(Counter((r["arch"], r["sharp"], r["rounding"]) for r in conversions),
                         dict.fromkeys(product(ARCHES, ("ON", "OFF"), ("native", "separate")), 3))
        for r in conversions:
            self.assertEqual(digest(DOCS / r["reference"]), r["sha256"])
            self.assertEqual(len(read("../" + r["reference"])), int(r["rows"]))

    def test_local_photos_are_aggregates_and_not_device_measurements(self):
        records = read("photos.csv")
        self.assertEqual(set(records[0]), set("workers megapixels orientation photos pixels "
                                             "y8_exact rgb8_exact hdr16_exact across_modes".split()))
        self.assertEqual(len(records), 8)
        for workers in ("1", "4"):
            group = [r for r in records if r["workers"] == workers]
            counts = {(r["megapixels"], r["orientation"]): int(r["photos"]) for r in group}
            self.assertEqual(counts, {("24", "1"): 6, ("24", "6"): 6, ("48", "1"): 2, ("48", "6"): 1})
            self.assertEqual(sum(int(r["pixels"]) for r in group), 439955712)
            for r in group:
                for k in ("y8_exact", "rgb8_exact", "hdr16_exact", "across_modes"):
                    self.assertEqual(r[k], r["photos"])
        for arch in ARCHES:
            rows = [r for r in read("devices.csv") if r["arch"] == arch]
            self.assertEqual(Counter(r["result"] for r in rows), {"checked": 100, "missing-table": 12})
            valid = [r for r in rows if r["result"] == "checked"]
            self.assertEqual({int(r["pixels"]) for r in valid}, {2919})
            self.assertEqual(max(int(r["max_codes"]) for r in valid), 7)
            for method, over_peak, max_codes in (("hdr-clip", 2177, 4), ("hdr-shoulder", 1298, 7)):
                cases = [r for r in valid if r["operation"] == method]
                self.assertEqual(len(cases), 25)
                self.assertEqual({int(r["over_peak"]) for r in cases}, {over_peak})
                self.assertEqual(max(int(r["max_codes"]) for r in cases), max_codes)
            self.assertEqual({(r["type"], r["intent"]) for r in rows if r["result"] == "missing-table"},
                             {("lut", "2")})
            charts = [r for r in read("chart.csv") if r["arch"] == arch]
            self.assertEqual({r["provider"] for r in charts}, {"Little CMS", "Rust"})
            self.assertTrue(all(r["patches"] == "175" and float(r["max_dE76"]) < 1.5 for r in charts))

    def test_sdk_slices_and_reproducible_inputs(self):
        forms = ("static", "shared")
        native = {("linux", arch) for arch in ARCHES} | {("windows", "x86_64"), ("macos", "arm64")}
        mobile = {("android", arch) for arch in ARCHES} | {("ios", "arm64"), ("ios-sim", "arm64"),
                                                          ("ios-sim", "x86_64")}
        link = {r["arch"]: r for r in read("sdk-linux.csv")}
        self.assertEqual(set(link), set(ARCHES))
        for file in ("sdks.csv", "sdks-pinned.csv"):
            rows = read(file)
            expected = {(p, a, form) for p, a in mobile for form in forms}
            if file == "sdks.csv":
                expected |= {(p, a, form) for p, a in native for form in forms}
                expected.add(("macos", "arm64", "framework"))
            self.assertEqual(len(expected), len(rows))
            self.assertEqual({(r["platform"], r["arch"], r["form"]) for r in rows}, expected)
            for r in rows:
                platform, arch, form = r["platform"], r["arch"], r["form"]
                self.assertEqual((r["functions"], r["objects"]), ("465", "1"))
                self.assertGreater(int(r["bytes"]), 0)
                self.assertRegex(r["commit"], "^[a-f0-9]{40}$")
                for k in ("sha256", "package_sha256"):
                    self.assertRegex(r[k], "^[a-f0-9]{64}$")
                if (platform, arch) in mobile:
                    self.assertEqual(r["link_codecs"], "none")
                elif form == "static":
                    self.assertEqual(r["link_codecs"], "aom dav1d de265 x265")
                if platform == "linux":
                    self.assertEqual(r["sha256"], link[arch][form + "_sha256"])
                    self.assertEqual(r["commit"], link[arch]["commit"])
                    if form == "shared":
                        self.assertEqual(r["link_codecs"], "libdav1d.so.7 libde265.so.0")
                self.assertEqual(r["on_demand"], "libaom.so.3 libx265.so.199"
                                 if platform == "linux" and form == "shared" else "none")
        for r in link.values():
            self.assertEqual(r["frames_sha256"], digest(DOCS / "c-sequences-public.csv"))
            self.assertEqual(r["wide_sha256"], digest(DOCS / "p20/distribution/c-heic-wide.csv"))
            self.assertEqual(r["static_sequences_sha256"], digest(DOCS / "p20/distribution/c-static-sequences.csv"))
        old = {r["arch"]: r for r in read("../p20/distribution/offline.csv")}
        rebuilt = {r["arch"]: r for r in read("offline.csv")}
        self.assertEqual(set(rebuilt), set(ARCHES))
        for arch in ARCHES:
            for key in ("image", "image_id", "debs", "installed", "pins", "inputs_sha256", "installed_sha256"):
                self.assertEqual(rebuilt[arch][key], old[arch][key])
            self.assertEqual(rebuilt[arch]["stable_exports"], "466")

    def test_local_replay_scope(self):
        entries = read("retained.csv")
        self.assertEqual(len({r["report"] for r in entries}), 20)
        self.assertEqual(len(entries), 20)
        self.assertEqual(sum(int(r["rows"]) for r in entries), 2200)
        for entry in entries:
            self.assertEqual(entry["arch"], "x86_64")
            self.assertTrue((ROOT / entry["client"]).is_file())
            target = DOCS / entry["report"]
            self.assertEqual(entry["sha256"], digest(target))
            with target.open(newline="") as stream:
                self.assertEqual(int(entry["rows"]), sum(1 for _ in csv.DictReader(stream)))
        seeks = Counter(r["rust"] for r in read("../avif-seek.csv"))
        self.assertEqual(seeks, {"same": 328, "fallback": 1, "missing-alpha": 1})
        exported = read("../sequence-export.csv")
        self.assertEqual(sum(int(r["frames"]) for r in exported), 574)
        self.assertEqual(Counter(r["rust"] for r in exported), {"exact": 58})
        self.assertEqual(Counter(r["ffmpeg"] for r in exported), {"exact": 50, "count": 8})
        self.assertEqual(Counter(r["libheif"] for r in exported),
                         {"exact": 30, "count": 20, "gap-unreported": 8})

    def test_workflow_and_archive_provenance(self):
        runs = read("workflows.csv")
        proof = {r["purpose"]: r for r in runs}
        self.assertEqual(len(runs), len(proof))
        self.assertEqual(len({r["run_id"] for r in runs}), len(runs))
        for r in runs:
            self.assertTrue((ROOT / r["workflow"]).is_file())
            self.assertRegex(r["revision"], "^[0-9a-f]{40}$")
            self.assertLess(r["started_utc"], r["completed_utc"])
            self.assertGreater(int(r["attempt"]), 0)
            self.assertEqual(r["conclusion"], "success")
        self.assertEqual(proof["core-ci"]["revision"], proof["paired-regression"]["revision"])
        origins = {"linux": "linux-sdk", "macos": "desktop-sdk", "windows": "desktop-sdk",
                   "android": "android-branch", "ios": "ios-branch", "ios-sim": "ios-branch"}
        for r in read("sdks.csv"):
            self.assertEqual(r["commit"], proof[origins[r["platform"]]]["revision"])
        for r in read("sdks-pinned.csv"):
            self.assertEqual(r["commit"], "01c85ceff4198390a5a6677d9bde9c36bb3ab548")
        names = {r["run_id"]: set() for r in runs}
        artifacts = read("artifacts.csv")
        self.assertEqual(len({r["id"] for r in artifacts}), len(artifacts))
        for a in artifacts:
            self.assertRegex(a["sha256"], "^[0-9a-f]{64}$")
            self.assertGreater(int(a["bytes"]), 0)
            group = names[a["run_id"]]
            self.assertNotIn(a["artifact"], group)
            group.add(a["artifact"])
        self.assertEqual(len(artifacts), 24)
        for purpose, expected in {
            "paired-regression": {"reports-x86_64", "reports-aarch64", "linux-summary", "p219-summary"},
            "android-pinned": {"mobile-android"},
            "ios-pinned": {"mobile-ios"},
            "android-branch": {"mobile-android-candidate"},
            "ios-branch": {"mobile-ios-candidate"},
            "linux-sdk": {"sdk-aarch64", "sdk-x86_64", "sdk-linkage-aarch64", "sdk-linkage-x86_64"},
            "desktop-sdk": {"sdk-macos-arm64", "sdk-windows-x86_64-gnu"},
            "arm-codecs": {"conditional-aarch64"},
            "offline-sdk": {"p193-summary"},
        }.items():
            self.assertEqual(names[proof[purpose]["run_id"]], expected)
        self.assertEqual(len(names[proof["conversions"]["run_id"]]), 8)
