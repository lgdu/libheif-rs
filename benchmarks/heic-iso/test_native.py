# SPDX-License-Identifier: LGPL-3.0-or-later
"""No codec, image files or specific architecture needed."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import native
import run


class NativeTest(unittest.TestCase):
    def test_signal_selection(self):
        self.assertEqual(run.output_signal({}), 'linear')
        for signal, transfer in [('pq', 16), ('hlg', 18)]:
            row = dict(mode='iso', output_primaries='Bt2020', output_depth=10,
                       output_transfer=transfer)
            self.assertEqual(run.output_signal(row, signal), signal)
            for mode in ('hdr', 'time'):
                self.assertEqual(run.operation(mode, 'iso', True, signal), signal+'-'+mode)
            for mode in ('map', 'rgb', 'meta', 'primaries'):
                self.assertEqual(run.operation(mode, 'iso', True, signal), mode)
            with self.assertRaises(ValueError):
                run.output_signal(row, 'linear')
            for bad in (dict(output_depth=16), dict(mode='oppo'), dict(output_primaries='Srgb')):
                with self.assertRaises(ValueError):
                    run.output_signal({**row, **bad})

    def test_arch_mismatch(self):
        with patch('platform.machine', return_value='x86_64'):
            with self.assertRaisesRegex(ValueError, 'native Linux aarch64'):
                native.host('aarch64', {0})

    def test_elf_and_feature(self):
        def cpuinfo(path):
            if path == Path('/proc/cpuinfo'):
                return 'processor : 0\nFeatures : fp asimd\n'
            return 'always [madvise] never'

        with (patch('sys.platform', 'linux'), patch('platform.machine', return_value='aarch64'),
              patch('os.sched_getaffinity', return_value={0}), patch.object(Path, 'read_text', cpuinfo),
              patch.object(Path, 'open') as stream):
            header = b'\x7fELF\x02\x01' + bytes(12)
            read = stream.return_value.__enter__.return_value.read
            read.return_value = header + bytes([183, 0])
            self.assertEqual(native.host('aarch64', {0})['feature'], 'asimd')
            read.return_value = header + bytes([62, 0])
            with self.assertRaisesRegex(ValueError, 'ELF'):
                native.host('aarch64', {0})
            with self.assertRaisesRegex(ValueError, 'available'):
                native.host('aarch64', {1})

    def test_two_core_jobs_bind_both_workers_and_verify_the_same_budget(self):
        with TemporaryDirectory() as tmp:
            photo = Path(tmp)/'input'
            photo.write_bytes(b'test')
            dest = Path(tmp)/'run'
            args = ['native.py', '--arch', 'aarch64', '--channels', '3',
                    '--signal', 'hlg',
                    '--single-cpu', '1', '--parallel-cpus', '0,1',
                    '--output', str(dest), '--photos', str(photo)]
            with (patch('sys.argv', args), patch.object(native, 'host', return_value={}),
                  patch.object(native, 'validate', return_value=('same',)) as validate,
                  patch.object(native.subprocess, 'run') as run):
                native.main()
            calls = [c.args[0] for c in run.call_args_list]
            self.assertNotIn('--parallel', calls[0])
            self.assertIn('--parallel', calls[1])
            self.assertEqual([a[a.index('--cpu')+1] for a in calls[:2]], ['1', '0,1'])
            self.assertTrue(all(a[a.index('--signal')+1] == 'hlg' for a in calls))
            self.assertEqual([c.args[2] for c in validate.call_args_list], [[1], [0,1]])
            self.assertEqual(calls[2][calls[2].index('--workers')+1], '2')
            self.assertEqual(json.loads((dest/'host.json').read_text())['parallel_cpus'], [0,1])

    def test_cohort(self):
        meta = dict(arch='aarch64', cpus=[0], requested=1, accepted=1, measurements=24,
                    mode='iso', runs=12, warmup=2, output_primaries='Bt2020',
                    display_headroom_stops=1, links={}, launcher='launcher', driver='driver')
        with TemporaryDirectory() as tmp, patch.object(native, 'audit') as audit:
            folder = Path(tmp)
            (folder/'metadata.json').write_text(json.dumps(meta))

            def validate(primaries='Srgb', stops=1, channels=3):
                (folder/'pixels.csv').write_text(
                    'name,map_channels,output_stops,source_primaries\n'
                    f'I01,3,{stops},{primaries}\n')
                return native.validate(folder, 'aarch64', [0], 1, channels)

            validate()
            audit.assert_called_once_with(folder)
            for invalid in [dict(primaries='Bt2020'), dict(stops=0.5), dict(channels=1)]:
                with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, 'cohort'):
                    validate(**invalid)
            (folder/'metadata.json').write_text(json.dumps({**meta, 'runs': 10}))
            with self.assertRaisesRegex(ValueError, 'runs'):
                validate()

    def test_10_bit_controls(self):
        common = dict(name='test', map_channels=3, depth=10, width=3840, height=2160,
                      map_width=1920, map_height=1080, scale=2, source_primaries='Bt2020',
                      base_stops=2, alt_stops=0, output_stops=1, gamma=1, gamma_g=1, gamma_b=1)
        rows = [dict(common, base_transfer=transfer, use_base_colour_space=use_base,
                     alternate_primaries=alt)
                for transfer, use_base, alt in [(16, 1, 2), (18, 1, 2), (16, 0, 12), (18, 0, 12)]]
        native.validate_controls(rows, hdr10=True)
        for invalid in (dict(depth=8), dict(base_transfer=16), dict(alternate_primaries=9),
                        dict(source_primaries='Srgb'), dict(base_stops=0), dict(map_width=1760)):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                native.validate_controls(rows[:3] + [{**rows[3], **invalid}], hdr10=True)
        with self.assertRaises(ValueError):
            native.validate_controls(rows)


if __name__ == '__main__':
    unittest.main()
