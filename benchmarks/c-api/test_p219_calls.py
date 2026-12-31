# SPDX-License-Identifier: LGPL-3.0-or-later
"""Client identity and coverage checks for independent plugin probes."""

from collections import defaultdict
from pathlib import Path
import os
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from p134_calls import driver, validate_direct


class DirectCalls(unittest.TestCase):
    def test_same_function_on_distinct_clients_is_not_a_comparison(self):
        names = [f"heif_f{i}" for i in range(465)]
        normal, extra, rust = [defaultdict(set) for _ in range(3)]
        for i, name in enumerate(names):
            (normal if i % 2 else extra)[name].add("client")
            rust[name].add("client")
        validate_direct(names, (normal, extra, rust))
        with self.assertRaises(ValueError):
            validate_direct(names[:-1] + names[:1], (normal, extra, rust))
        rust[names[-1]] = {"other"}
        with self.assertRaisesRegex(ValueError, names[-1]):
            validate_direct(names, (normal, extra, rust))

    @unittest.skipUnless(os.name == "posix", "Linux call driver")
    def test_fourth_provider_has_an_independent_shutdown_counter(self):
        with TemporaryDirectory() as tmp, patch.dict(os.environ, {"CC": "echo", "C_API_WORK": tmp}):
            cc = driver(Path(tmp), "CC")
            for source in ("client.c", "p193_plugins.c", "discovery.c", "p235/reload.c", "consumer.cc"):
                with self.subTest(source=source):
                    args = [cc, "benchmarks/c-api/" + source, "-o", tmp + "/consumer"]
                    line = subprocess.check_output(args, text=True)
                    self.assertEqual("calls.h" in line, source in {"client.c", "consumer.cc"})
                    self.assertNotIn("calls.h", subprocess.check_output([*args, "-shared"], text=True))


if __name__ == "__main__":
    unittest.main()
