# SPDX-License-Identifier: LGPL-3.0-or-later
"""Test the replay audit with small, isolated fixtures and the frozen path lists."""

import csv
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import regression as audit


class RegressionTests(unittest.TestCase):
    def test_sample_identities_not_just_counts(self):
        heic = audit.records(audit.DOCS / 'heic-public.csv')
        avif = audit.records(audit.DOCS / 'avif-official.csv')
        audit.check_paths(heic, avif)
        for group, modes in ((heic, {'rgb8', 'rgba8'}), (avif, {'primary'})):
            a, b = [r for r in group if r['mode'] in modes][:2]
            with patch.dict(a, b), self.assertRaisesRegex(ValueError, 'sample inventory'):
                audit.check_paths(heic, avif)

    def test_audit_rejects_missing_changed_or_reused_baselines(self):
        groups = [('corpus', 'samples', 'heic-public avif-official'), ('P10.1', 'frames', 'avif-sequence')]
        with TemporaryDirectory() as tmp, patch.object(audit, 'GROUPS', groups):
            results = Path(tmp)
            for name in ('heic-public', 'avif-official'):
                (results / (name + '.csv')).write_bytes((audit.DOCS / (name + '.csv')).read_bytes())
            with self.assertRaisesRegex(ValueError, 'missing'):
                audit.collect(results)
            new = audit.result_file(results, 'avif-sequence')
            new.parent.mkdir()
            old = audit.DOCS / new.name
            new.write_bytes(old.read_bytes() + b'\n')
            with self.assertRaisesRegex(ValueError, 'differs'):
                audit.collect(results)
            new.write_bytes(old.read_bytes())
            report = list(csv.DictReader(StringIO(audit.collect(results).decode())))
            self.assertEqual([r['rows'] for r in report], ['207', '281', '314'])
            new.unlink()
            new.symlink_to(old)
            with self.assertRaisesRegex(ValueError, 'baseline used as input'):
                audit.collect(results)
