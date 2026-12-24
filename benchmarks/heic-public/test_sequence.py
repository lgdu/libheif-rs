# SPDX-License-Identifier: LGPL-3.0-or-later
import csv
from hashlib import sha256
from io import BytesIO
import unittest

import sequence


class PublicSequence(unittest.TestCase):
    def test_inventory_and_per_frame_evidence(self):
        sample, = [s for s in sequence.manifest() if s['category'] == 'sequence']
        self.assertEqual((sample['source'], sample['path']),
                         ('heic.fyi', 'image-sequence.heics'))
        with sequence.BASELINE.open(newline='') as stream:
            rows = list(csv.DictReader(stream))
        self.assertEqual(len(rows), 24)
        self.assertEqual(sum(int(r['sample_bytes']) for r in rows), 41891)
        self.assertEqual(len({r['yuv_sha256'] for r in rows}), 24)
        for i, row in enumerate(rows):
            self.assertEqual(tuple(int(row[k]) for k in ('index', 'pts', 'duration', 'timescale',
                                                        'sync', 'width', 'height', 'bits', 'sampling')),
                             (i, i*1024, 1024, 12288, int(i == 0), 640, 480, 8, 420))
            for name in ('sample_sha256', 'yuv_sha256'):
                self.assertRegex(row[name], '^[0-9a-f]{64}$')
            for name in ('libheif_ffmpeg', 'rust_libheif', 'rust_ffmpeg'):
                self.assertEqual(row[name], 'same')
            self.assertEqual(row['threads_1_4_equal'], 'True')

    def test_packet_timing_offset_and_payload_are_checked_independently(self):
        packet = dict(pts=0, dts=0, duration=1024, size='3', pos='2', flags='K__',
                      data_hash='SHA256:'+sha256(b'abc').hexdigest())
        frame = dict(pts=0, duration=1024, key_frame=1, pkt_pos='2', width=640,
                     height=480, pix_fmt='yuvj420p', color_range='pc')

        def check(p=packet, f=frame, sample=b'abc'):
            return sequence.compare_sample(0, b'__abc', p, f, BytesIO(b'0 1024 3 1\nabc'),
                                           BytesIO(b'1024 3\n'+sample))

        self.assertEqual(check()['sample_bytes'], 3)
        for wrong in [dict(p=dict(packet, duration=1025)), dict(f=dict(frame, pts=1)),
                      dict(p=dict(packet, pos='1'), f=dict(frame, pkt_pos='1')),
                      dict(p=dict(packet, flags='___')), dict(sample=b'abd')]:
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                check(**wrong)

    def test_chroma_mismatch_and_truncated_output_are_not_ignored(self):
        pixels = bytes(sum(sequence.PLANE_BYTES))
        header = b'0 1024 640 480 8 420\n'
        for data in (pixels[:-1]+b'x', pixels[:-1]):
            with self.assertRaisesRegex(ValueError, 'Cr'):
                sequence.compare_pixels(dict(index=0, pts=0, duration=1024),
                                        {'rust/4': BytesIO(header+data)}, BytesIO(pixels))


if __name__ == '__main__':
    unittest.main()
