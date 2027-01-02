# SPDX-License-Identifier: LGPL-3.0-or-later
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import extended
import p201_linkage
import p204_snapshot
from release_report import ARCHES, DOCS, read, verify_rgb


class OfflineRelease(unittest.TestCase):
    def test_only_workspace_versions_can_change(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["member"]\n'
                                             '[workspace.package]\nversion = "0.2.0"\n')
            (root / "member").mkdir()
            (root / "member/Cargo.toml").write_text('[package]\nname = "heif-core"\n')
            member = b'[[package]]\nname = "heif-core"\nversion = "0.2.0"\n'
            external = b'[[package]]\nname = "external"\nversion = "0.2.0"\n'
            lock = root / "Cargo.lock"
            lock.write_bytes(member + external)
            current, baseline = p204_snapshot.cargo_digests(root)
            self.assertEqual(current, sha256(lock.read_bytes()).hexdigest())
            self.assertEqual(baseline, sha256(member.replace(b'0.2.0', b'0.1.0') + external).hexdigest())
            lock.write_bytes(member + external.replace(b'0.2.0', b'0.3.0'))
            self.assertNotEqual(p204_snapshot.cargo_digests(root)[1], baseline)
            lock.write_bytes(external)
            with self.assertRaises(ValueError):
                p204_snapshot.cargo_digests(root)

    def test_release_uses_the_same_sharpyuv_in_all_workspaces(self):
        root = p204_snapshot.ROOT
        release = p204_snapshot.sharp_source(p204_snapshot.SHARP_010)
        for lock in [root / "Cargo.lock", *(root / "benchmarks").rglob("Cargo.lock")]:
            if "target" in lock.parts:
                continue
            lines = lock.read_bytes().splitlines()
            self.assertEqual([line for line in lines if b"/lgdu/sharpyuv-rs.git" in line],
                             [release], lock)

    def test_both_package_locks_stay_bound_to_checkout_and_snapshot(self):
        cargo = p204_snapshot.cargo_digests(p204_snapshot.ROOT)
        for row in p204_snapshot.read(p204_snapshot.BASELINE):
            # P19 stores the full system package list used for P20.
            data = json.loads((DOCS / "p19/distribution" / (row["arch"] + "-packages.lock")).read_bytes())
            data["cargo_lock"] = cargo[0]
            lock = (json.dumps(data, indent=2, sort_keys=True) + "\n").encode()
            current = sha256(lock).hexdigest()
            old = row["lock_sha256"]
            p204_snapshot.check_lock(lock, old, current, cargo)
            with self.assertRaises(ValueError):
                p204_snapshot.check_lock(lock, old, "0" * 64, cargo)
            with self.assertRaises(ValueError):
                p204_snapshot.check_lock(lock, old, current, ("0" * 64, cargo[1]))
            altered = lock.replace(b"libx265-dev", b"libx265-alt")
            with self.assertRaises(ValueError):
                p204_snapshot.check_lock(altered, old, sha256(altered).hexdigest(), cargo)


class StaticClients(unittest.TestCase):
    def test_static_excludes_shared_provider_and_requires_bundled_decoder(self):
        with TemporaryDirectory() as folder:
            sdk = Path(folder)
            decoder, wrong, shared = [sdk / f for f in ('libde265.so.0', 'other.so.0', 'libheif.so.1')]
            for file in (decoder, wrong, shared):
                file.touch()
            good = f'libde265.so.0 => {decoder} (0x1)\n'
            with patch.multiple(p201_linkage, APPLE=False, WINDOWS=False):
                with patch.object(p201_linkage, 'output', return_value=good):
                    p201_linkage.linked(sdk/'client', True, shared, decoder, {})
                for listing in ['', good + f'libheif.so.1 => {shared} (0x2)\n', f'libde265.so.0 => {wrong} (0x1)\n']:
                    with self.subTest(listing=listing), patch.object(p201_linkage, 'output', return_value=listing):
                        with self.assertRaises(ValueError):
                            p201_linkage.linked(sdk/'client', True, shared, decoder, {})

    def test_static_must_match_entire_animation_transcript(self):
        args = SimpleNamespace(work=Path('.'), original=Path('upstream'), rust=Path('shared'))
        player = Path('static/sequence')
        with patch.object(extended, 'run', side_effect=[b'frame 0 40 hash', b'frame 0 40 hash',
                                                        b'frame 0 41 hash']) as run:
            with self.assertRaisesRegex(ValueError, 'static animation transcript'):
                extended.public(args, static=player)
        self.assertEqual(run.call_args.args[:2], (player, player))


class NativeReports(unittest.TestCase):
    def setUp(self):
        self.timings = read(DOCS/'p13-rgb8.csv')

    def test_call_report_client_names(self):
        from p134_calls import client_name
        self.assertEqual(client_name("tmp123/relations"), "relation_cases/relations")
        self.assertEqual(client_name("tmp456/consumer"), "relation_cases/consumer")
        self.assertEqual(client_name("p134-tracks/cxx"), "p134-tracks/cxx")
        self.assertEqual(client_name("tmp123/other"), "tmp123/other")

    def test_both_linux_panels_are_complete(self):
        self.assertEqual(len(self.timings), 32)
        for arch in ARCHES:
            verify_rgb(arch, [row for row in self.timings if row['arch'] == arch])
        native = read(DOCS/'p13-native.csv')
        self.assertEqual([row['arch'] for row in native], list(ARCHES))
        for row in native:
            self.assertEqual([int(row[k]) for k in ('exports', 'heic', 'avif', 'exact',
                                                    'both_rejected', 'only_rust', 'frames')],
                             [466, 106, 251, 350, 6, 1, 119])
        controls = read(DOCS/'p13-quality.csv')
        self.assertEqual(Counter((r['arch'], r['codec'], r['sources']) for r in controls),
                         Counter((a, c, s) for a in ARCHES for c in ('heic', 'avif')
                                 for s in ('synthetic', 'public')))
        for row in controls:
            count = 8 if row['sources'] == 'public' else 21
            for field in ('cases', 'equal_pixels', 'equal_mdat', 'equal_files'):
                self.assertEqual(int(row[field]), count)
            self.assertEqual(row['original_bytes'], row['rust_bytes'])

    def test_reject_incomplete_or_mismatched_panel(self):
        rows = [r for r in self.timings if r['arch'] == ARCHES[0]]
        for invalid in (rows[1:], rows + rows[:1]):
            with self.assertRaises(ValueError):
                verify_rgb(ARCHES[0], invalid)
        for field, value in [('arch', ARCHES[1]), ('rust_median_ns', 'nan'), ('original_peak_kib', '0'),
                             ('rgb_sha256', '0'*64), ('width', '0'), ('cpus', '3')]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                verify_rgb(ARCHES[0], [{**rows[0], field: value}, *rows[1:]])

    def test_fma_replay_is_separate(self):
        rows = read(DOCS/'p13-rounding.csv')
        self.assertEqual([r['arch'] for r in rows], list(ARCHES))
        for r in rows:
            self.assertEqual(int(r['channels']), 1280*854*3)
            self.assertEqual((int(r['changed']), int(r['max_abs'])), (35, 1))
            self.assertNotEqual(r['reference_sha256'], r['fused_sha256'])
        self.assertEqual(rows[0]['fused_sha256'], rows[1]['fused_sha256'])
