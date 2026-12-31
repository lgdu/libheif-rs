# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cargo and rustdoc may group tests differently on the two native images."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from conditional import align, cases
from conditional_pair import compare, inventory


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

    def test_conditional_pair_rechecks_logs_and_avoids_double_counting(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            case = ('heif_core', 'tests/alpha.rs', 'fixture')
            csv = work / 'conditional.csv'
            csv.write_text('group,crate,harness,test,result\nfixtures,heif_core,tests/alpha.rs,fixture,ok\n')
            with patch('conditional_pair.replayed') as replay, patch('conditional_pair.cases') as passed:
                replay.return_value = [('fixtures', *case, 'ok')]
                passed.return_value = [case]
                with self.assertRaisesRegex(ValueError, 'counted twice'):
                    inventory(work, 'neon')
                passed.return_value = [('heif_core', 'tests/alpha.rs', 'regular_one')]
                replay.return_value = [('fixtures', *case[:-1], 'different', 'ok')]
                with self.assertRaisesRegex(ValueError, 'differs'):
                    inventory(work, 'neon')

    def test_conditional_pair_keeps_architecture_specific_rows(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            (work / 'conditional.csv').write_text('group,crate,harness,test,result\n')
            common = ('heif_core', 'tests/alpha.rs', 'fixture')
            only = ('heif_heic', 'unittests src/lib.rs', 'hdr::neon::tests::matrix_stages')
            with patch('conditional_pair.inventory', side_effect=[
                {common: 'pinned'}, {common: 'pinned', only: 'neon'},
            ]):
                compare({'x86_64': work, 'aarch64': work}, work / 'summary')
            output = (work / 'summary/rust-tests.csv').read_text().splitlines()
            self.assertEqual(output, [
                'crate,harness,test,x86_64,aarch64',
                'heif_core,tests/alpha.rs,fixture,pinned,pinned',
                'heif_heic,unittests src/lib.rs,hdr::neon::tests::matrix_stages,,neon',
            ])
