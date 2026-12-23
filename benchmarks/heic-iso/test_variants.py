# SPDX-License-Identifier: LGPL-3.0-or-later
"""Synthetic layout and arithmetic checks without HEVC data or codecs."""
import importlib
from pathlib import Path
from struct import pack, unpack_from
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import native
import run
import variants
from fixtures import icc


def recipe_layout():
    # Only the required metadata landmarks. No photo or compressed data.
    src = bytearray(variants.SIZE)

    def put(pos, fmt, *items):
        blob = pack('>' + fmt, *items)
        src[pos:pos+len(blob)] = blob

    put(0, 'I4s4s', 32, b'ftyp', b'heic')
    put(32, 'I4s', 2138, b'meta')
    put(91, 'I4sIHHIHH', 260, b'idat', 257, 3840, 2160, 257, 1920, 1080)
    put(120, 'BIIII', 192, 0, 1000000, 2300448, 1000000)
    for c in range(3):
        put(153+40*c, 'II', 1, 1)
    put(929, 'I4s', 395, b'hvcC')
    for start in variants.SPS_STARTS:
        put(start-2, 'HH', 45, 0x4201)
        put(start+30, 'BBB', 2, 26, 10)
    for pos, spec in ((1344, (1,13,5,0)), (1835, (2,2,5,128)), (1938, (9,18,9,0))):
        put(pos, 'I4s4sHHHB', 19, b'colr', b'nclx', *spec)
    put(1411, 'I4sB', 9, b'irot', 0)
    for pos, w, h in ((1379,3840,2160), (1870,1920,1080), (1902,3840,2160)):
        put(pos, 'I4sIII', 20, b'ispe', 0, w, h)
    put(2104, 'I4sHHHH', 16, b'dimg', 11, 2, 5, 10)
    put(2170, 'I4s', len(src)-2170, b'mdat')
    return src


class ControlsTest(unittest.TestCase):
    def test_controls(self):
        source = recipe_layout()
        rows = []
        for name in variants.NAMES:
            data = variants.variant(source, name)
            self.assertEqual(data[2170:], source[2170:])
            mw, mh = unpack_from('>HH', data, 111)
            self.assertEqual((mw, mh), unpack_from('>II', data, 1882))
            primary, transfer = unpack_from('>HH', data, 1356)
            for start in variants.SPS_STARTS:
                self.assertEqual(data[start+30:start+33], bytes([primary*2, transfer*2, 10]))
            use_base = (data[120] >> 6) & 1
            alt = 2 if use_base else unpack_from('>H', data, 1950)[0]
            b, d, a, e = unpack_from('>IIII', data, 121)
            gamma = [n/dn for n,dn in (unpack_from('>II', data, 153+40*c) for c in range(3))]
            rows.append(dict(name=name, depth=8, map_channels=3, width=3840, height=2160, map_width=mw,
                             map_height=mh, scale=2 if mw == 1920 else 0, output_stops=1,
                             base_stops=b/d, alt_stops=a/e, use_base_colour_space=use_base,
                             source_primaries={1:'Srgb', 9:'Bt2020'}[primary], base_transfer=transfer,
                             alternate_primaries=alt, gamma=gamma[0], gamma_g=gamma[1], gamma_b=gamma[2]))
        native.validate_controls(rows[:4])
        self.assertEqual(gamma, [.75, .9, 1.])
        with self.assertRaises(ValueError):
            native.validate_controls([rows[-1], *rows[1:4]])
        with self.assertRaises(ValueError):
            native.validate_controls(rows[:3] + [rows[0]])

    def test_invalid_layout(self):
        for pos in (0, 120, 1024, 1419, 1882, 2108, 2170):
            src = recipe_layout()
            src[pos] ^= 1
            with self.subTest(pos=pos), self.assertRaises(ValueError):
                variants.variant(src, 'F01')

    def test_metadata(self):
        for n in (10, 20):
            data = b'1 ' * n
            self.assertEqual(len(run.parse_meta(data, 'oppo')), n)
            self.assertEqual(run.parse_meta(data + b'0 12 16 8', 'iso')[-4:], [0, 12, 16, 8])
            self.assertEqual(run.parse_meta(data + b'1 2 18 10', 'iso')[-4:], [1, 2, 18, 10])
            self.assertEqual(run.parse_meta(data + b'1 2 2 8', 'iso')[-4:], [1, 2, 2, 8])
            for extra in (b'', b'0 2 16 8', b'1 12 13 10', b'1 2 99 8', b'1 2 13', b'1 2 16 12'):
                with self.assertRaises(ValueError):
                    run.parse_meta(data + extra, 'iso')

    def test_icc_reference(self):
        import numpy as np
        reference = importlib.import_module('check-reference')
        x = np.array([0., .25, .5, .75, 1.])
        with TemporaryDirectory() as tmp:
            path = Path(tmp)/'input'
            path.write_bytes(icc.profile(False))
            gamma = reference.icc_curve(path)
            np.testing.assert_allclose(reference.linearise(x, 2, gamma), x**(563/256))
            path.write_bytes(icc.profile(True))
            curve = reference.icc_curve(path)
            np.testing.assert_allclose(reference.linearise(x, 2, curve), x**2.1, atol=.5/65535)
            # Halfway between two serialized knots, not the power function.
            midpoint = reference.linearise(np.array([.5/256]), 2, curve)
            self.assertAlmostEqual(midpoint[0], (curve[0]+curve[1])/(2*65535))
            path.write_bytes(icc.profile(False)*2)
            with self.assertRaisesRegex(ValueError, 'one ICC'):
                reference.icc_curve(path)

    def test_output_signals(self):
        import numpy as np
        reference = importlib.import_module('check-reference')
        x = np.array([[0.,0.,0.], [1.,1.,1.], [2.,2.,2.], [1.,0.,0.]])
        for transfer, expected in [(16, [0,594,669,594]), (18, [0,767,881,811])]:
            codes = reference.signal10(x, transfer)
            np.testing.assert_array_equal(codes[:,0], expected)
            np.testing.assert_array_equal(codes[-1,1:], 0)
            restored = reference.linearise(codes/1023., transfer)
            np.testing.assert_allclose(restored, x, atol=.01)

    def test_independent_math(self):
        import numpy as np
        reference = importlib.import_module('check-reference')
        white = np.ones(3)
        np.testing.assert_allclose(reference.linearise(white, 16), 10000/203)
        np.testing.assert_allclose(reference.linearise(white, 18), 1000/203)
        np.testing.assert_array_equal(reference.linearise(np.zeros(3), 18), 0.)
        # The same luminance factor scales all three components, even
        # for a saturated colour. A component-wise gamma would differ.
        scene = np.array([1/12, 1/48, 0.])
        y = .2627/12 + .6780/48
        np.testing.assert_allclose(reference.linearise(np.array([.5, .25, 0.]), 18),
                                   (1000/203)*y**.2*scene)
        row = dict(base_stops=2, alt_stops=0, output_stops=1, base_transfer=16)
        linear, headroom = reference.reconstruct(row, white, 2., .1, .2)
        self.assertEqual(headroom, 2)
        np.testing.assert_allclose(linear, (10000/203+.1)*.5-.2)
        row.update(base_stops=0, alt_stops=1, base_transfer=13, source_primaries='Srgb',
                   output_primaries='Bt2020', use_base_colour_space=0, alternate_primaries=12)
        linear, _ = reference.reconstruct(row, np.array([1.,0.,0.]), np.array([1.,0.,0.]), 0., 0.)
        np.testing.assert_allclose(linear, np.array([.62740390,.06909729,.01639144])
                                   + .82246197*np.array([.75383303,.04574385,-.00121034]), atol=1e-7)

    def test_raw_hlg10(self):
        # Two adjacent 10-bit codes straddle the inverse OETF transition.
        # Unity gains leave the expected RGB16 determined by HLG alone.
        reference = importlib.import_module('check-reference')
        row = dict(name='test', mode='iso', depth=10, verified='True', tmap_equal='True',
                   width=2, height=1, map_width=1, map_height=1, map_channels=1,
                   base_stops=2, alt_stops=0, output_stops=1, base_transfer=18,
                   source_primaries='Bt2020', gain_min=0, gain_max=0, gamma=1,
                   base_offset=0, alt_offset=0)
        data = dict(rgb=pack('<HHH', 511, 511, 511)+pack('<HHH', 512, 512, 512),
                    map=bytes(1), hdr=pack('<HHH', 8164, 8164, 8164)+pack('<HHH', 8203, 8203, 8203))

        def run_worker(command, stdout, **kwargs):
            stdout.write(data[command[-1]])

        with patch.object(reference.subprocess, 'run', side_effect=run_worker):
            def check():
                return reference.check(Path(__file__), 'test', {}, row)
            self.assertEqual(check()[1:4], (6, 6, 0))
            row['source_primaries'] = 'Srgb'
            with self.assertRaisesRegex(ValueError, 'HLG'):
                check()
            data['rgb'] = pack('<H', 1024)*6
            with self.assertRaisesRegex(ValueError, '10 bits'):
                check()


if __name__ == '__main__':
    unittest.main()
