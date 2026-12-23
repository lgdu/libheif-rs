# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check the isolated worker protocols without invoking a codec."""
from io import BytesIO
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import run


class WorkingHeapProtocol(unittest.TestCase):
    def read(self, rust, mode, counters):
        # Both workers return the same 9x7 RGB8 image (189 visible bytes).
        args = SimpleNamespace(threads=1, quality=80, warnings=set())
        if rust:
            response = SimpleNamespace(returncode=0, stderr=b"", stdout=f"9 7 189 1000 {counters}".encode())
            with patch.object(run.subprocess, "run", return_value=response):
                return run.rust_once(args, "avif-decode", BytesIO(), (9, 7), mode)
        with patch.object(run, "invoke", return_value=f"{counters} 9 7 189 1000 0 0 0 128"):
            return run.once(args, "avif-decode", BytesIO(), (9, 7), mode=mode)[1]

    def test_exclusions_in_the_cli(self):
        def sample(n):
            return {"runs": [{"excluded_output_bytes": n}] * 2}

        self.assertEqual(run.excluded_bytes_label([sample(0)]), "0")
        self.assertEqual(run.excluded_bytes_label([sample(189)] * 2), "189")
        self.assertEqual(run.excluded_bytes_label([sample(189), sample(192)]), "varies")

    def test_working_peak_can_precede_output_allocation(self):
        # 120 temporary bytes, then just 30 remain live when output is allocated.
        for rust in (False, True):
            with self.subTest(rust=rust):
                heap = self.read(rust, "heap", "0 0 219 3 120 189" if rust else "0 0 219 3 0 120 189")
                time = self.read(rust, "time", "300 2 0 0 0 0" if rust else "300 0 0 0 2 0 0")
                for trial in (time | heap, heap | time):
                    self.assertEqual(trial["core_ns"], 700)
                    self.assertEqual(trial["core_peak_bytes"], 219)
                    self.assertEqual(trial["working_peak_bytes"], 120)
                    self.assertEqual(trial["excluded_output_bytes"], 189)
                    self.assertEqual(trial["output_bytes"], 189)

    def test_zero_working_bytes_can_still_have_one_owned_allocation(self):
        for rust in (False, True):
            heap = self.read(rust, "heap", "0 0 189 1 0 189" if rust else "0 0 189 1 0 0 189")
            self.assertEqual((heap["core_peak_bytes"], heap["working_peak_bytes"]), (189, 0))
            self.assertEqual((heap["allocations"], heap["excluded_output_bytes"]), (1, 189))

    def test_reject_inconsistent_owned_heap_counters(self):
        for peak, allocations, working, excluded in [
            (219, 3, -1, 189), (219, 3, 220, 189),   # working outside the measured heap
            (219, 3, 29, 189), (188, 3, 1, 189),     # inconsistent with the output allocation
            (219, 3, 219, 0), (219, 3, 120, 188),    # missed all or part of the owned output
            (219, 3, 120, 190), (219, 0, 120, 189),  # excluded padding or missing allocations
        ]:
            for rust in (False, True):
                counters = f"0 0 {peak} {allocations}" + ("" if rust else " 0") + f" {working} {excluded}"
                with self.subTest(rust=rust, counters=counters), self.assertRaisesRegex(RuntimeError, "heap"):
                    self.read(rust, "heap", counters)

    def test_reject_old_worker_protocols_and_nonzero_heap_fields_during_timing(self):
        for rust in (False, True):
            time = "300 2 0 0" if rust else "300 0 0 0 2"
            heap = "0 0 219 3" if rust else "0 0 219 3 0"
            for mode, counters in [("time", time), ("heap", heap), ("heap", heap + " 120"),
                                   ("time", time + " 1 0"), ("time", time + " 0 189")]:
                with self.subTest(rust=rust, mode=mode, counters=counters), self.assertRaises(RuntimeError):
                    self.read(rust, mode, counters)
