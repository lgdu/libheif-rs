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
                for fmt in (*layouts, *p6.TWELVE_BIT):
                    for pattern in ("gradient", "limited"):
                        with self.subTest(codec=codec, fmt=fmt, pattern=pattern):
                            path = Path(folder) / f"{fmt}-{pattern}.{codec}"
                            getattr(p6, codec)(path, fmt, w, h, pattern)
                            depth = run.fidelity.NATIVE_LAYOUT[fmt][0]
                            dx = 1 if "444" in fmt else 2
                            dy = 2 if "420" in fmt else 1
                            chroma = 0 if fmt.startswith("gray") else ((w+dx-1)//dx)*((h+dy-1)//dy)
                            expected = (w*h + 2*chroma) * (2 if depth > 8 else 1)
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
                                if depth > 8:
                                    samples = native.read()
                                    self.assertTrue(any(v & 3 for v in samples[::2]))
                                    self.assertLess(max(samples[1::2]), 1 << (depth - 8))
                                    if depth == 12:
                                        self.assertGreater(max(samples[1::2]), 3)
                                if depth == 12:
                                    with tempfile.TemporaryFile() as tmp, self.assertRaisesRegex(
                                            RuntimeError, "unsupported primary"):
                                        run.once(args, case, source, size, tmp, "verify420")
                                for mode in ("verify-native", "verify-borrowed", "verify-planar-into"):
                                    with tempfile.TemporaryFile() as rust:
                                        run.rust_once(args, case, source, size, mode, rust, buffer_bytes=expected)
                                        run.require_same(native, rust, mode)
                                with tempfile.TemporaryFile() as rgb, tempfile.TemporaryFile() as rust:
                                    run.once(args, case, source, size, rgb)
                                    run.rust_once(args, case, source, size, "verify-rgb", rust)
                                    run.require_same(rgb, rust, "RGB8")

    def test_seventh_inputs_and_output_order(self):
        modes = ["RGB8", "planar", "planar-into", "borrowed"]
        with tempfile.TemporaryDirectory() as folder, patch.object(p6, "PICTURES", [(65, 67, "gradient")]):
            root = Path(folder)
            jobs = list(p6.prepare(root, "seventh-decode"))
            self.assertEqual(len(jobs), 32)
            self.assertEqual({(case, spec["format"]) for _, case, _, spec in jobs},
                             {(codec + "-decode", fmt) for codec in ("heic", "avif")
                              for fmt in ("gray12le", "yuv420p12le", "yuv422p12le", "yuv444p12le")})
            self.assertEqual(len({spec["sha256"] for *_, spec in jobs}), 8)

            def result(output, name, case, options, spec, batch, cpu):
                return {"name": name, "cpu": cpu, "batch": batch}

            with patch.object(p6, "measure", side_effect=result) as call:
                p6.batches(root, jobs, [1, 2])
            for i in range(0, len(jobs), 4):
                spec = jobs[i][3]
                trials = [c for c in call.call_args_list if c.args[4]["sha256"] == spec["sha256"]]
                self.assertEqual([c.args[4]["path"] for c in trials], modes + modes[::-1])
                self.assertEqual({c.kwargs["cpu"] for c in trials}, {1 + (i // 4) % 2})
                for c in trials:
                    mode = c.args[4]["path"]
                    self.assertEqual(c.args[3][2:], [] if mode == "RGB8" else ["--" + mode])

    def test_sixth_buffer_costs_and_paired_order(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(p6, "PICTURES", [(65, 67, "gradient")]):
            root = Path(folder)
            jobs = list(p6.prepare(root, "sixth-decode"))
            self.assertEqual(len(jobs), 8)
            for first, second in zip(jobs[::2], jobs[1::2], strict=True):
                self.assertEqual(first[3]["sha256"], second[3]["sha256"])
                self.assertEqual((first[3]["path"], second[3]["path"]), ("planar", "planar-into"))
            jobs = list(p6.prepare(root, "sixth-encode"))
            self.assertEqual(len(jobs), 24)
            self.assertEqual({job[1] for job in jobs}, {"heic-encode"})

            def result(output, name, case, options, spec, batch, cpu):
                return {"name": name, "cpu": cpu, "batch": batch}

            with patch.object(p6, "measure", side_effect=result) as call:
                p6.batches(root, jobs[:4], [1, 2])
            for i, cpu in enumerate((1, 2)):
                trials = [c.args[4]["path"] for c in call.call_args_list if c.kwargs["cpu"] == cpu]
                self.assertEqual(trials, ["read-only", "in-place", "in-place", "read-only"])
                self.assertEqual(len({c.args[4]["input_format"] for c in call.call_args_list
                                      if c.kwargs["cpu"] == cpu}), 1)
                self.assertEqual({c.args[4]["lossless"] for c in call.call_args_list
                                  if c.kwargs["cpu"] == cpu}, {jobs[2*i][3]["lossless"]})

        # This diagnostic includes the final file and the extra input capacity.
        trials = [{"caller_buffer_bytes": 1050, "core_ns": t, "core_peak_bytes": 100,
                   "working_peak_bytes": 10, "output_bytes": 90, "excluded_output_bytes": 90,
                   "buffer_setup_ns": s} for t, s in [(10, 500), (400, 20), (40, 30)]]
        sample = {"input_bytes": 1000, "runs": trials}
        report = {"settings": {"buffer_mode": "in-place"},
                  "rust": {"measurements": {"heic-encode": [sample]}}}
        costs = p6.buffer_costs(report, "heic-encode", "in-place")
        self.assertEqual(costs["peak_with_extra_bytes"], 150)
        self.assertEqual(costs["buffer_setup_ms"], 30/1e6)
        self.assertEqual(costs["core_with_setup_ms"], 420/1e6)
        trials[-1]["caller_buffer_bytes"] += 1
        with self.assertRaisesRegex(RuntimeError, "inconsistent buffer"):
            p6.buffer_costs(report, "heic-encode", "in-place")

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
                case = "avif-decode"
                for label, impl in (("reference", raw), ("rust", raw["rust"])):
                    summary = impl["summary"][case]
                    trial, = impl["measurements"][case][0]["runs"]
                    self.assertEqual(int(row[label + "_peak_bytes"]), summary["core_peak_bytes"])
                    self.assertEqual(int(row[label + "_working_peak_bytes"]), summary["working_peak_bytes"])
                    self.assertEqual(int(row[label + "_excluded_output_bytes"]), trial["excluded_output_bytes"])
                self.assertEqual(int(row["target_working_peak_bytes"]), raw["summary"][case]["target_working_peak_bytes"])
                trial, = raw["rust"]["measurements"][case][0]["runs"]
                self.assertEqual(trial["working_peak_bytes"], 0)
                self.assertEqual(trial["excluded_output_bytes"], 0 if pixels == "borrowed" else trial["output_bytes"])
                self.assertEqual(trial["output_bytes"], 65*67*(3 if pixels == "RGB8" else 2))
                if pixels == "borrowed":
                    self.assertEqual((trial["core_peak_bytes"], trial["allocations"]), (0, 0))
                else:
                    self.assertEqual(trial["core_peak_bytes"], trial["output_bytes"])
