# SPDX-License-Identifier: LGPL-3.0-or-later
import unittest
from p225_mobile import HASH, android, ios
import p231_mobile as cold
from test_p225_mobile import TAG, kotlin, swift


def android_log():
    data = kotlin()
    for label in "ab":
        prefix = f"I HeifExample: {label * 32} "
        at = prefix + "Resumed grid displayed\n"
        events = (
            "Saved grid source",
            "Background preview released",
            "New process restored grid request",
            f"Restored grid displayed 8064x6048 {HASH}",
        )
        data = data.replace(
            at,
            at
            + "".join(prefix + e + "\n" for e in events)
            + "Android background trim and cold restart passed\n",
        )
    return data


def ios_log():
    data = swift()
    for form in ("dynamic", "static"):
        line = f"UIKit {form} cancellation and foreground recovery passed\n"
        data = data.replace(
            line,
            "released preview\n"
            + line
            + f"restored 8064x6048 {HASH}\nUIKit {form} injected warning and cold restart passed\n"
            f"iOS simulator {form} passed\n",
        )
    return data


class RestartReport(unittest.TestCase):
    def test_distinguish_launches_from_links_and_in_process_retries(self):
        a, i = android_log(), ios_log()
        rows = list(cold.checked([*android(a, TAG), *ios(i, TAG)], a, i))
        self.assertEqual(len(rows), 12)
        self.assertEqual([r["cold_restart"] for r in rows if r["pressure"]], [HASH] * 4)
        self.assertTrue(all(not r["cold_restart"] for r in rows if r["target"] == "device"))

    def test_stale_restart_wrong_hash_or_wrong_apple_platform(self):
        a, i = android_log(), ios_log()
        for bad in (
            a.replace("a" * 32, "b" * 32),
            a.replace("Saved grid source", "", 1),
            a.replace("New process restored grid request", "", 1),
            a.replace("Restored grid displayed 8064", "Restored grid displayed 8024", 1),
        ):
            with self.assertRaises(ValueError):
                cold.android(bad)
        for bad in (
            i.replace("released preview", "", 1),
            i.replace("restored", "", 1),
            i.replace("simulator static", "simulator dynamic", 1),
            i + "using sysroot",
            i + "no platform load command",
        ):
            with self.assertRaises(ValueError):
                cold.ios(bad)
