# SPDX-License-Identifier: LGPL-3.0-or-later
import unittest

from p20_heic import account


class HeicClocks(unittest.TestCase):
    def setUp(self):
        self.grid = dict(wall_ns=100, process_ns=186, caller_ns=50, native_sum_ns=140,
                         native_union_ns=85, native_api_cpu_ns=35, native_child_cpu_ns=98,
                         calls=132, contexts=4, requested=4, children=4, packets=16, planes=12)

    def test_worker_cpu_is_not_counted_in_container_time(self):
        self.assertEqual(account(self.grid, True, 2, True), (15, 53, 53))
        inline = dict(self.grid, requested=0, children=0, native_child_cpu_ns=0, native_api_cpu_ns=133)
        self.assertEqual(account(inline, True, 2, False), (15, 53, 53))
        serial = dict(self.grid, native_sum_ns=85, native_api_cpu_ns=30,
                      native_child_cpu_ns=51, process_ns=98)
        self.assertEqual(account(serial, True, 1, True), (15, 17, 15))

    def test_incomplete_clocks_are_rejected(self):
        for update in (dict(requested=0), dict(children=3), dict(native_child_cpu_ns=0),
                       dict(native_child_cpu_ns=152), dict(native_api_cpu_ns=0),
                       dict(contexts=0), dict(packets=2), dict(planes=9), dict(calls=1),
                       dict(native_sum_ns=84), dict(native_union_ns=100)):
            with self.subTest(update=update), self.assertRaises(ValueError):
                account({**self.grid, **update}, True, 2, True)
        for grid, cpus, upstream in ((True, 1, True), (True, 2, False), (False, 2, True)):
            with self.subTest(args=(grid, cpus, upstream)), self.assertRaises(ValueError):
                account(self.grid, grid, cpus, upstream)


if __name__ == "__main__":
    unittest.main()
