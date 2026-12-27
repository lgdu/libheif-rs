# SPDX-License-Identifier: LGPL-3.0-or-later
import hashlib
from pathlib import Path
from subprocess import CalledProcessError
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from corpus import download, RAW, CHARTS


class Download(unittest.TestCase):
    def test_retries_exact_revision_and_verifies_contents(self):
        commit = RAW["heic-rs"].split("/")[-1]
        url = f'https://raw.githubusercontent.com/{RAW["heic-rs"]}/tests/fixtures/input.heic'

        def outage(cmd, check):
            if cmd[-1] == url:
                raise CalledProcessError(22, cmd)
            self.assertEqual(cmd[-1], f'https://api.github.com/repos/tbraun96/heic-rs/contents/tests/fixtures/input.heic?ref={commit}')
            self.assertEqual(cmd[cmd.index('--max-filesize')+1], '2')
            cmd[cmd.index('-o')+1].write_bytes(b'ok')

        with TemporaryDirectory() as tmp, patch('pinned_input.subprocess.run', side_effect=outage) as run:
            target = Path(tmp) / 'input'
            with self.assertRaisesRegex(ValueError, 'checksum'):
                download(url, target, 2, '0'*64)
            self.assertFalse(target.exists())
            download(url, target, 2, hashlib.sha256(b'ok').hexdigest())
            self.assertEqual(target.read_bytes(), b'ok')
            self.assertEqual(run.call_count, 4)

    def test_never_substitutes_unrelated_urls(self):
        with TemporaryDirectory() as tmp, patch('pinned_input.subprocess.run', side_effect=CalledProcessError(22, [])) as run:
            with self.assertRaises(CalledProcessError):
                download(CHARTS, Path(tmp) / "file", 20, '0'*64)
            run.assert_called_once()
