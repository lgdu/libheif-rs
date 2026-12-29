# SPDX-License-Identifier: LGPL-3.0-or-later
from hashlib import sha256
from io import BytesIO
from pathlib import Path
import platform
import re
import tarfile
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from p20_dynamic import ENGINES, STAGES, TRIALS, account, occupancy, summarize
from p20_residency import SIZES
from p20_dynamic_report import (
    DIGESTS, check_builds, check_full_times, check_stages, check_times, compare_hosts,
    verify_package, verify_snapshot,
)
from p20_sdk_images import ROOT, controls, verify_images
from release_rgb import SDK_SHA256, check_providers


class DynamicClient(unittest.TestCase):
    def test_shared_sdk_forwards_the_encoder_bridges_typed_controls(self):
        bridge = (ROOT / "crates/heif-avif/src/aom.c").read_text()
        runtime = (ROOT / "tools/release/aom-runtime.c").read_text()
        controls = set(re.findall(
            r"(?:\bCONTROL\(|\baom_codec_control\([^,]+,\s*)([A-Z0-9_]+)\s*,", bridge))
        self.assertIn("AOME_SET_TUNING", controls)
        self.assertIn("AV1E_SET_LOSSLESS", controls)
        self.assertEqual(controls, set(re.findall(r"\bPASS\(([A-Z0-9_]+)\)", runtime)))

    def test_linux_package_contains_the_measured_pair_and_decoder(self):
        with TemporaryDirectory(prefix="SDK downloads ") as d:
            path = Path(d) / "sdk.tar.gz"
            revision = "c"*40
            contents = {"COMMIT": (revision+"\n").encode(), "lib/libheif.a": b"static",
                        "lib/libheif.so.1": b"DSO", "libde265-rs/lib/libde265.so.0": b"HEVC"}
            with tarfile.open(path, "w:gz") as archive:
                for name, data in contents.items():
                    item = tarfile.TarInfo("sdk/" + name)
                    item.size = len(data)
                    archive.addfile(item, BytesIO(data))
            build = dict(arch="aarch64", revision=revision, rust=sha256(b"DSO").hexdigest(),
                         archive=sha256(b"static").hexdigest(), libde265_rs=sha256(b"HEVC").hexdigest())
            package = dict(arch="aarch64", commit=revision, sha256=sha256(path.read_bytes()).hexdigest(),
                           shared_bytes="3", static_bytes="6")
            verify_package(path, build, package)
            for field in ("rust", "archive", "libde265_rs"):
                with self.subTest(field=field), self.assertRaises(ValueError):
                    verify_package(path, {**build, field: "a"*64}, package)
            for change in ({"commit": "b"*40}, {"arch": "x86_64"}, {"static_bytes": "5"},
                           {"shared_bytes": "6"}, {"sha256": "f"*64}):
                with self.subTest(change=change), self.assertRaises(ValueError):
                    verify_package(path, build, {**package, **change})

    def test_recorded_clients_replay_and_share_installed_artifacts(self):
        folder = ROOT / "docs/p20/perf"
        verify_snapshot(folder, "c")
        small = verify_snapshot(folder, "sdk")
        images = verify_snapshot(folder, "sdk-images")
        plain = verify_snapshot(folder, "sdk-c11")
        plain_images = verify_snapshot(folder, "sdk-c11-images")
        compare_hosts(small, plain)
        compare_hosts(images, plain_images)
        self.assertEqual([r["c11_client"] for r in plain], [r["c11_client"] for r in plain_images])
        for a, b in zip(small, images, strict=True):
            for key in ("arch", "revision", "original", "rust", "libde265", "libde265_rs",
                        "dav1d", "archive"):
                self.assertEqual(a[key], b[key], key)

    def test_sdk_images_require_the_complete_reference_panel(self):
        for arch in ("aarch64", "x86_64"):
            rows = [dict(ref, source="P20", path=name,
                         original_median_ns="130.5", rust_median_ns="100",
                         original_peak_kib="149", rust_peak_kib="100")
                    for (name, _), ref in controls(arch).items()]
            self.assertEqual(len(rows), 26)
            self.assertEqual(len({row["path"] for row in rows}), 14)
            verify_images(arch, rows)
            for change in (dict(codec="wrong"), dict(arch="wrong"), dict(source="other"),
                           dict(cpus="4"), dict(rgb_sha256="a"*64), dict(width="1"),
                           dict(rust_median_ns="nan"), dict(original_peak_kib="0")):
                with self.subTest(arch=arch, change=change), self.assertRaises(ValueError):
                    verify_images(arch, [dict(rows[0], **change), *rows[1:]])
            for invalid in (rows[1:], [rows[-1], *rows[1:]]):
                with self.assertRaises(ValueError):
                    verify_images(arch, invalid)

    def test_sdk_provider_requires_bundled_decoder_and_identical_av1(self):
        with TemporaryDirectory(prefix="moved sdk ") as directory:
            root = Path(directory)
            heif = root / "lib/libheif.so.1"
            original = root / "native/libde265.so.0"
            decoder = root / "libde265-rs/lib/libde265.so.0"
            av1 = root / "libdav1d.so.7"
            for p in (heif, original, decoder, av1):
                p.parent.mkdir(exist_ok=True, parents=True)
                p.write_bytes(b"placeholder")
            baseline, sdk = (original, av1), (decoder, av1)
            check_providers(baseline, baseline, heif, None)
            for other, packaged in ((sdk, None), (baseline, root), (sdk, root)):
                with self.assertRaises(ValueError):
                    check_providers(baseline, other, heif, packaged)
            with patch("release_rgb.digest", side_effect=lambda p: SDK_SHA256["x86_64"]
                       if p == decoder else "0"*64), patch.object(platform, "machine", return_value="x86_64"):
                check_providers(baseline, sdk, heif, root)
                with self.assertRaises(ValueError):
                    check_providers(baseline, (decoder, root/"libdav1d.so.6"), heif, root)
                with self.assertRaises(ValueError):
                    check_providers(baseline, sdk, original, root)

    def test_do_not_mix_sdk_and_native_controls(self):
        arch, rev = "aarch64", "1"*40
        native = dict(arch=arch, **{k: f"{i:064x}" for i, k in enumerate(sorted(DIGESTS))})
        sdk = dict(native, libde265_rs=SDK_SHA256[arch], sdk_revision=rev,
                   archive="a"*64, full_trials="b"*64)
        check_builds(arch, native)
        check_builds(arch, sdk, rev)
        plain = dict(sdk, c11_client="c"*64, HEIC_client="d"*64, AVIF_client="e"*64,
                     resident="f"*64)
        check_builds(arch, plain, rev, plain_c=True)
        compare_hosts([sdk], [plain])
        for k in ("rust", "original", "libde265", "libde265_rs", "arch", "dav1d", "archive"):
            with self.subTest(k=k), self.assertRaises(ValueError):
                compare_hosts([sdk], [{**plain, k: "5"*64}])
        for k in ("HEIC_client", "AVIF_client", "resident"):
            with self.subTest(k=k), self.assertRaises(ValueError):
                compare_hosts([sdk], [{**plain, k: sdk[k]}])
        with self.assertRaises(ValueError):
            check_builds(arch, sdk, rev, plain_c=True)
        with self.assertRaises(ValueError):
            check_builds(arch, plain, rev)
        for values, revision in ((native, rev), (sdk, None), (sdk, "0"*40),
                                 (dict(sdk, libde265=SDK_SHA256[arch]), rev),
                                 (dict(sdk, libde265_rs=SDK_SHA256["x86_64"]), rev)):
            with self.assertRaises(ValueError):
                check_builds(arch, values, revision)

    def test_full_pairs_have_independent_median_and_peak(self):
        key = dict(arch="aarch64", codec="AVIF", source="source", path="file", cpus="1")
        row = dict(key, original_median_ns="105.5", rust_median_ns="85.5",
                   original_peak_kib="131", rust_peak_kib="111")
        trials = [dict(key, trial=str(i+1), engine=tag, ns=str(i+n), peak_kib=str(31+n-i))
                  for i in range(TRIALS)
                  for tag, n in [(e, 100 if e == "original" else 80)
                                 for e in (reversed(ENGINES) if i%2 else ENGINES)]]
        check_full_times(row, trials)
        for change in (dict(trial="2"), dict(engine="rust"), dict(peak_kib="130"),
                       dict(ns="-1"), dict(ns="300"), dict(cpus="2")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                check_full_times(row, [dict(trials[0], **change), *trials[1:]])
        with self.assertRaises(ValueError):
            check_full_times(row, trials[:-1])

    def test_report_rebuilds_each_pair_and_rejects_substitutions(self):
        key = dict(arch="aarch64", codec="AVIF", source="source", path="file", cpus="2")
        row = dict(key, original_median_ns="1000", rust_median_ns="1300",
                   original_peak_kib="100", rust_peak_kib="70")
        trials = []
        for rnd in range(TRIALS):
            for engine in (ENGINES if rnd%2 else reversed(ENGINES)):
                ns = 100 if engine == "rust" else 200
                trials.append(dict(key, engine=engine, trial=str(rnd+1), wall_ns=str(ns+300),
                                   native_api_cpu_ns="250", native_sum_ns="300",
                                   native_union_ns="300", process_ns="400", caller_ns="300",
                                   child_ns="0", contexts="1", calls="8", callbacks="0",
                                   max_threads="1", pools="0", children="0",
                                   self_ns=str(ns), clock="wall"))
        self.assertEqual(check_times(1, row, trials)["both_ok"], "1")
        for change in (dict(trial="2"), dict(engine="original"), dict(self_ns="1"),
                       dict(cpus="1"), dict(clock="process")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                check_times(1, row, [dict(trials[0], **change), *trials[1:]])
        sizes = {k: "4" for k in SIZES}
        snaps = [dict(key, engine=e, stage=s, **sizes, total_kib=str(len(sizes)*4))
                 for e in ENGINES for s in STAGES.values()]
        check_stages(row, snaps)
        for change in (dict(engine="rust"), dict(stage="init"), dict(heif_kib="0"),
                       dict(total_kib="100")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                check_stages(row, [dict(snaps[0], **change), *snaps[1:]])

    def test_mapping_ownership_and_spaces(self):
        names = ["", "[heap]", "[stack]", "/tmp/moved lib/libheif.so.1",
                 "/lib/libde265.so.0", "/lib/libdav1d.so.7", "/lib/libx265.so.215",
                 "/lib/libaom.so.3", "/lib/libstdc++.so.6", "[vdso]"]
        maps = "".join(f"0000-1000 r--p 00000000 00:00 0 {name}\n"
                       "Size: 2048 kB\nRss: 4 kB\nAnonymous: 0 kB\n" for name in names)
        self.assertEqual(occupancy(maps), dict(total_kib=40, anonymous_kib=12, heif_kib=4,
                                               decoders_kib=8, encoders_kib=8, other_kib=8))
        with self.assertRaises(ValueError):
            occupancy("Rss: 4 kB\n")

    def test_clocks_and_overlap(self):
        base = dict(wall_ns=500, process_ns=720, native_api_cpu_ns=350, child_ns=100,
                    native_sum_ns=300, native_union_ns=300, caller_ns=130, children=2,
                    calls=48, contexts=2)
        hevc = dict(base, requested=2, packets=4, planes=6)
        av1 = dict(base, child_ns=0, children=0, pools=0, max_threads=1, callbacks=1)
        self.assertEqual(account(hevc, "HEIC", 1), dict(clock="wall", self_ns=200))
        self.assertEqual(account(hevc, "HEIC", 2), dict(clock="process", self_ns=270))
        self.assertEqual(account(av1, "AVIF", 2), dict(clock="process", self_ns=370))
        self.assertEqual(account(dict(av1, contexts=1, pools=1, children=2, child_ns=5,
                                      max_threads=2), "AVIF", 2), dict(clock="wall", self_ns=200))
        for patch in ({"child_ns": 0}, {"native_union_ns": 290}, {"children": 1}, {"planes": 4}):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                account(dict(hevc, **patch), "HEIC", 1)

    def test_peak_uses_only_uninstrumented_score(self):
        row = dict(original_median_ns=1000, rust_median_ns=1300, original_peak_kib=100, rust_peak_kib=70)
        trials = [dict(trial=i+1, engine=e, self_ns=elapsed, contexts=1, clock="wall")
                  for i in range(TRIALS) for e, elapsed in (("original", 200), ("rust", 100))]
        result = summarize(row, trials)
        self.assertEqual((result["self_ok"], result["memory_ok"], result["both_ok"]), (1, 1, 1))
        self.assertLess(float(result["overall_speedup"]), 1)
        self.assertEqual(summarize(dict(row, rust_peak_kib=71), trials)["both_ok"], 0)
        with self.assertRaises(ValueError):
            summarize(row, trials[:-1])
