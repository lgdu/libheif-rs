# SPDX-License-Identifier: LGPL-3.0-or-later
"""Fast tests for the original-header client's per-channel comparison."""

from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from planes import MODES, Provider, decode, digest, parse, verdict


Y = 'a' * 64
A = 'b' * 64
MONO = f'pref=2/0,ok,2/0,11x7,1,Y:11x7:16/10:{Y},Alpha:11x7:16/12:{A}'
PACKED = f'pref=2/0,ok,1/13,11x7,1,packed:11x7:64/10:{Y}'


class PlaneComparison(unittest.TestCase):
    def test_independent_depth_and_visible_bytes(self):
        original = parse(MONO)
        self.assertEqual(original.layout, '2/0 11x7 1 Y:11x7:16/10 Alpha:11x7:16/12')
        self.assertEqual(verdict(original, parse(MONO)), ('exact', ''))
        for old, new in [('16/12', '16/10'), ('Y:11x7', 'Y:10x7'), (',1,Y:', ',0,Y:')]:
            self.assertEqual(verdict(original, parse(MONO.replace(old, new))), ('metadata', 'layout'))
        self.assertEqual(verdict(original, parse(MONO.replace(A, Y))), ('pixels', 'Alpha'))
        self.assertEqual(verdict(parse(PACKED), parse(PACKED.replace(Y, A))), ('pixels', 'packed'))

    def test_failures_are_distinct_from_invalid_client_records(self):
        read = parse('read,2,100')
        decode_error = parse('pref=0/1,decode,2,100')
        self.assertEqual(verdict(read, decode_error), ('both-rejected', 'preferred status'))
        self.assertEqual(verdict(read, parse(MONO))[0], 'only-rust')
        self.assertEqual(verdict(parse(MONO), read)[0], 'only-original')
        for text in ('', 'pref=1/3', 'read,0,0', 'decode,2,100', MONO[:-1], MONO.replace('Alpha:', 'Y:')):
            with self.subTest(text=text), self.assertRaises(ValueError):
                parse(text)


class ComparatorRun(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        work = Path(folder.name)
        self.args = SimpleNamespace(work=work, original=work / 'libheif.so.1',
                                    modes=MODES, reuse_original=False, resume=True)
        self.path = work / 'source'
        self.path.write_bytes(b'fixture')
        self.key = ('HEIC', 'test', 'source')

    def test_explicit_mode_uses_reference_planes_even_when_rgb_is_preferred(self):
        ref = parse(f'pref=1/3,ok,0/3,1x1,0,Y:1x1:8/8:{Y},Cb:1x1:8/8:{A},Cr:1x1:8/8:{A}')
        libs = {'original': Mock(), 'rust': Mock()}
        libs['original'].read.return_value = ref
        libs['rust'].read.return_value = parse(ref.text.replace('pref=1/3', 'pref=0/3'))
        row, detail = decode(self.args, libs, self.key, self.path, digest(self.path))
        self.assertEqual(row['explicit_request'], '444')
        self.assertEqual(row['explicit'], 'metadata')
        self.assertNotEqual(row['original_sha256'], row['rust_sha256'])
        self.assertEqual([r[3] for r in detail], MODES)
        for lib in libs.values():
            self.assertEqual(lib.read.call_count, len(MODES))
            lib.read.assert_any_call(self.path, digest(self.path), '444')

    def test_failed_reference_cannot_supply_an_explicit_request(self):
        lib = Mock()
        lib.read.return_value = parse('read,2,100')
        row, detail = decode(self.args, {'original': lib}, self.key, self.path, digest(self.path))
        self.assertEqual(row['explicit'], 'no-source')
        self.assertEqual(len(detail), len(MODES) - 1)
        with self.assertRaisesRegex(ValueError, 'fixture digest'):
            decode(self.args, {'original': lib}, self.key, self.path, 'invalid')

    @patch('planes.subprocess.run')
    def test_resume_requires_identical_library_client_input_and_request(self, run):
        run.return_value = SimpleNamespace(returncode=0, stderr='', stdout=MONO)
        client = self.args.work / 'client'
        client.write_bytes(b'client')
        self.args.original.write_bytes(b'original')

        def read(request='native'):
            return Provider(self.args, 'original').read(self.path, digest(self.path), request)

        self.assertEqual(read(), read())
        self.assertEqual(run.call_count, 1)
        read('passthrough')
        self.path.write_bytes(b'new fixture')
        read()
        client.write_bytes(b'new client')
        read()
        self.args.original.write_bytes(b'new library')
        read()
        self.assertEqual(run.call_count, 5)
