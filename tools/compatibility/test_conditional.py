# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cargo and rustdoc may group tests differently on the two native images."""
from pathlib import Path
import tempfile
import unittest

from conditional import align, cases


class BatchTests(unittest.TestCase):
    def test_split_compile_fail_batch(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            (work / 'workspace.err').write_text(
                '     Running unittests src/lib.rs (target/debug/deps/heif_core-abcd)\n'
                '   Doc-tests heif_core\n   Doc-tests heif_avif\n')
            empty = '\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored;\n'

            def batch(path, name):
                return (f'\nrunning 1 test\ntest crates/{path}/src/lib.rs - {name} ... ok\n'
                        'test result: ok. 1 passed; 0 failed; 0 ignored;\n')

            (work / 'workspace.log').write_text(empty + batch('heif-core', 'example')
                                                + batch('heif-core', 'compile fail')
                                                + batch('heif-avif', 'example'))
            found = cases(work, 'workspace', 'ok')
            self.assertEqual([x[0] for x in found], ['heif_core', 'heif_core', 'heif_avif'])

    def test_reject_lost_targets_and_unattributed_batches(self):
        regular = ('tests/alpha.rs', 'target/alpha', '')
        docs = ('', '', 'heif_core')
        for runs, logs in [
            ([regular, docs], ['']),
            ([regular], ['', '']),
            ([docs, regular], ['', '']),
            ([docs], ['test crates/heif-avif/src/lib.rs - example ... ok']),
            ([docs], ['test result: FAILED. 0 passed; 1 failed; 0 ignored;']),
        ]:
            with self.subTest(runs=runs, logs=logs), self.assertRaises(ValueError):
                list(align(runs, logs))
