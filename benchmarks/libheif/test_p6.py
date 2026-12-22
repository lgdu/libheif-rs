# SPDX-License-Identifier: LGPL-3.0-or-later
"""End-to-end correctness of P6 examples, independent of performance thresholds."""
import csv
import json
import os
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import p6
import run


@unittest.skipUnless(run.WORKER.is_file() and all(p.is_file() for p in run.RUST_DECODERS.values()),
                     "build reference and Rust workers")
class NativeLayouts(unittest.TestCase):
    def test_independent_planes_and_rgb8(self):
        size = w, h = 129, 97
        args = SimpleNamespace(threads=1, quality=80, warnings=set(), pattern="gradient")
        with tempfile.TemporaryDirectory() as folder:
            for codec in ("heic", "avif"):
                case = codec + "-decode"
                layouts = p6.NEW_LAYOUTS + (("yuv444p", "yuv444p10le") if codec == "heic" else ())
                for fmt in layouts:
                    for pattern in ("gradient", "limited"):
                        with self.subTest(codec=codec, fmt=fmt, pattern=pattern):
                            path = Path(folder) / f"{fmt}-{pattern}.{codec}"
                            getattr(p6, codec)(path, fmt, w, h, pattern)
                            pixels = w * h if fmt.startswith("gray") else (w + 2*((w+1)//2))*h
                            if fmt.startswith("yuv444"):
                                pixels = 3*w*h
                            depth = 10 if "10" in fmt else 8
                            expected = pixels * (2 if depth == 10 else 1)
                            with path.open("rb") as source, tempfile.TemporaryFile() as native, \
                                    tempfile.TemporaryFile() as independent:
                                run.once(args, case, source, size, native, "verify-native")
                                run.fidelity.independent_decode(run.once, args, codec + "-encode",
                                                                source, size, independent)
                                self.assertEqual(independent.tell(), expected)
                                run.require_same(native, independent, "native vs FFmpeg", run.PLANE_HEADER.size)
                                native.seek(0)
                                *nclx, bits, layout = run.PLANE_HEADER.unpack(native.read(run.PLANE_HEADER.size))
                                self.assertEqual(run.PLANE_FORMATS[bits, layout], fmt)
                                self.assertEqual(nclx, [1, 1, 1, 0] if pattern == "limited" else [1, 13, 6, 1])
                                if depth == 10:
                                    self.assertTrue(any(v & 3 for v in native.read()[::2]))
                                for mode in ("verify-native", "verify-borrowed"):
                                    with tempfile.TemporaryFile() as rust:
                                        run.rust_once(args, case, source, size, mode, rust)
                                        run.require_same(native, rust, mode)
                                with tempfile.TemporaryFile() as rgb, tempfile.TemporaryFile() as rust:
                                    run.once(args, case, source, size, rgb)
                                    run.rust_once(args, case, source, size, "verify-rgb", rust)
                                    run.require_same(rgb, rust, "RGB8")

    def test_fifth_decode_inputs(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(p6, "PICTURES", [(127, 97, "gradient")]):
            jobs = list(p6.prepare(Path(folder), "fifth-decode"))
            self.assertEqual(len(jobs), 6)
            self.assertEqual({spec["format"] for *_, spec in jobs}, {"yuv444p", "yuv444p10le"})
            for fmt in ("yuv444p", "yuv444p10le"):
                selected = [j for j in jobs if j[3]["format"] == fmt]
                self.assertEqual(len({job[3]["sha256"] for job in selected}), 1)
                self.assertEqual({tuple(job[2][2:]) for job in selected}, {(), ("--planar",), ("--borrowed",)})

    def test_paired_modes_use_the_same_file(self):
        # One case in all three modes exercises the driver without measuring
        # a real corpus or assuming a particular CI runner's speed.
        with tempfile.TemporaryDirectory() as folder, patch.object(p6, "PICTURES", [(65, 67, "limited")]):
            root = Path(folder)
            groups = list(p6.prepare(root, "third"))
            self.assertEqual(len(groups), 22)
            self.assertEqual(len({job[3]["sha256"] for job in groups}), 11)
            selected = [job for job in groups if job[1] == "avif-decode" and job[3]["format"] == "gray10le"]
            self.assertEqual(len(selected), 3)
            cpu = min(os.sched_getaffinity(0))
            real_measure = p6.measure
            with patch.object(p6, "measure", side_effect=lambda *a, **kw: real_measure(*a, runs=1, **kw)):
                p6.batches(root, selected, [cpu])
            with (root / "summary.csv").open() as summary:
                rows = list(csv.DictReader(summary))
            self.assertEqual(len(rows), 6)
            for row in rows:
                name = row["name"]
                raw = json.loads((root / f"{name}-{row['batch']}.json").read_text())
                pixels = raw["settings"]["pixels"]
                self.assertEqual(raw["system"]["cpu_affinity"], [cpu])
                self.assertEqual(raw["verified"], ["RGB8", "Y10", "NCLX"])
                trial, = raw["rust"]["measurements"]["avif-decode"][0]["runs"]
                self.assertEqual(trial["output_bytes"], 65*67*(3 if pixels == "RGB8" else 2))
                if pixels == "borrowed":
                    self.assertEqual((trial["core_peak_bytes"], trial["allocations"]), (0, 0))
                else:
                    self.assertEqual(trial["core_peak_bytes"], trial["output_bytes"])
