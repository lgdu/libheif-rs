# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recheck the saved Linux evidence and the browser collection policy."""

import unittest

from p23_artifacts import lifetime, raw_differences
from p23_report import PANELS, PINNED, canonical, digest, fingerprint, read


class PublishedLinux(unittest.TestCase):
    def test_raw_changes_use_keys_not_positions(self):
        a = dict(codec="AVIF", intent="1", value="2")
        b = dict(codec="HEIC", intent="2", value="3")
        case = "p235-display"
        self.assertEqual(list(raw_differences(case, [a, b], [b, a])), [])
        self.assertEqual(
            list(raw_differences(case, [a, b], [b | {"value": "4"}, a])),
            [(case, "codec=HEIC intent=2", "value", "3", "4")],
        )
        for invalid in ([a], [a, b, b], [a, b | {"new": "0"}]):
            with self.assertRaises(ValueError):
                list(raw_differences(case, [a, b], invalid))

    def test_rebuild_normalized_results_from_the_shipped_raw_tables(self):
        # A file hash alone would not recheck the constraints on scheduling,
        # resource use, floating point error or the order of plugin selection.
        data = PINNED.parent
        rows = read(data / "p23-pair.csv")
        pins = {r["panel"]: r["normalized_sha256"] for r in read(PINNED)}
        self.assertEqual(len(rows), len(PANELS))
        self.assertEqual({r["panel"] for r in rows}, PANELS.keys())
        changes = []
        for row in rows:
            name = row["panel"]
            with self.subTest(panel=name):
                x86 = data / (name + ".csv")
                arm = data / (name + "-aarch64.csv")
                distinct = row["x86_64_sha256"] != row["aarch64_sha256"]
                self.assertEqual(arm.exists(), distinct)
                self.assertEqual(digest(x86), row["x86_64_sha256"])
                self.assertEqual(digest(arm if distinct else x86), row["aarch64_sha256"])
                table = canonical(name, read(x86))
                self.assertEqual(len(table), int(row["rows_per_host"]))
                self.assertEqual(fingerprint(table), pins[name])
                self.assertEqual(row["normalized_sha256"], pins[name])
                if distinct:
                    self.assertEqual(canonical(name, read(arm)), table)
                    changes.extend(raw_differences(name, read(x86), read(arm)))
        self.assertEqual(changes, [tuple(r.values()) for r in read(data / "platform-differences.csv")])


class BrowserRecovery(unittest.TestCase):
    def setUp(self):
        self.row = dict(
            profile="firefox",
            forced_gc="0",
            memories="2",
            freed_memories="0",
            output_views="6",
            freed_views="0",
            listeners="0",
            right_frames="2",
        )

    def test_only_passive_collection_timing_can_vary(self):
        first = lifetime(self.row)
        self.assertEqual(first, lifetime(dict(self.row, freed_views="2")))
        self.assertNotEqual(first, lifetime(dict(self.row, right_frames="1")))
        for change in (
            {"listeners": "1"},
            {"freed_views": "7"},
            {"freed_memories": "-1"},
            {"forced_gc": "1"},
        ):
            with self.assertRaises(ValueError):
                lifetime(dict(self.row, **change))

    def test_active_collection_is_mandatory_on_chromium(self):
        row = dict(self.row, profile="chromium", forced_gc="1", freed_memories="2", freed_views="6")
        self.assertEqual(lifetime(row)["right_frames"], "2")
        for change in ({"freed_views": "5"}, {"freed_memories": "1"}, {"forced_gc": "0"}):
            with self.assertRaises(ValueError):
                lifetime(dict(row, **change))
