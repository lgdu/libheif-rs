# SPDX-License-Identifier: LGPL-3.0-or-later
import unittest

from p225_mobile import CPP, HASH, RETRY, android, common, ios

REV = "1" * 40
TAG = "0.3.0"


def native():
    return (
        f"Prepared libheif-rs-{TAG} at {REV} and libde265-rs v0.1.2\n" + (RETRY + "\n" + CPP + "\n") * 2
    )


def kotlin():
    log = native() + "x86_64 API 35 page size 4096\nx86_64 shared and static C/C++ replay passed\n"
    for ch in "ab":
        for text in (
            "Kotlin, JNI and both Prefab providers passed",
            "Grid ready for background",
            "Background cancelled request",
            "Resumed grid displayed",
        ):
            log += f"I HeifExample: {ch * 32} {text}\n"
        log += "Android activity cancellation and foreground recovery passed\n"
    return log + "libheif-rs-0.2.0-android.aar: OK\nKotlin consumer with published v0.2.0 passed\n"


def swift():
    log = native().split(RETRY, 1)[0]
    for form in ("dynamic", "static"):
        for triple in ("aarch64-apple-ios", "aarch64-apple-ios-sim", "x86_64-apple-ios"):
            log += f"{form} {triple} C / C++ / Swift clients linked\n"
        log += "Swift reader passed\n" * 2 + f"{RETRY}\n{CPP}\n"
        log += f"resumed 8064x6048 {HASH}\nUIKit {form} cancellation and foreground recovery passed\n"
    return log


class MobileReport(unittest.TestCase):
    def test_missing_retry_or_different_core(self):
        common(native(), TAG, REV)
        for bad in (
            native().replace(CPP, "", 1),
            native().replace(RETRY, "", 1),
            native().replace(REV, "2" * 40),
            native().split(RETRY)[0] + native(),
        ):
            with self.assertRaises(ValueError):
                common(bad, TAG, REV)

    def test_kotlin_runs_are_independent(self):
        original = kotlin()
        results = list(android(original, TAG))
        self.assertEqual(len(results), 6)
        self.assertNotIn("a" * 32, str(results))
        self.assertEqual([r["version"] for r in results if "JNI" in r["client"]], [TAG, "0.2.0"])
        for bad in (
            original.replace("a" * 32, "b" * 32),
            original.replace("a" * 32, "c" * 32, 1),
            original.replace("Background cancelled request", "", 1),
            original.replace("0.2.0-android.aar: OK", "bad digest"),
        ):
            with self.assertRaises(ValueError):
                list(android(bad, TAG))

    def test_recreate_preserves_one_owner_and_one_completion(self):
        first = "Kotlin, JNI and both Prefab providers passed"
        log = kotlin()
        for key in ("a" * 32, "b" * 32):
            prefix = f"I HeifExample: {key} "
            log = log.replace(prefix + first, prefix + "Recreating activity after fixture checks\n"
                              + prefix + "Reused completed fixture checks\n" + prefix + first)
        self.assertEqual(list(android(log, TAG, recreate=True)), list(android(kotlin(), TAG)))
        for bad in (kotlin(), log.replace("a" * 32, "b" * 32, 1),
                    log.replace("Reused completed fixture checks", "other", 1),
                    log.replace(first, first + "\nI HeifExample: " + "a" * 32 + " " + first, 1)):
            with self.assertRaises(ValueError):
                list(android(bad, TAG, recreate=True))

    def test_device_link_never_counts_as_execution(self):
        results = [*ios(swift(), TAG), *android(kotlin(), TAG)]
        links = [
            r
            for r in results
            if r["target"] == "device" or (r["platform"], r["arch"]) == ("ios", "x86_64")
        ]
        self.assertEqual(len(links), 6)
        self.assertTrue(
            all(
                r["result"] == "linked-only"
                and not any(r[k] for k in ("large_grid", "cancel", "foreground"))
                for r in links
            )
        )

    def test_swift_requires_both_linkage_modes(self):
        log = swift()
        for bad in (
            log.replace("UIKit dynamic", "UIKit static"),
            log.replace(RETRY, "", 1).replace(RETRY, RETRY + "\n" + RETRY),
            log.replace("resumed", "", 1),
            log.replace("static x86_64-apple-ios", "", 1),
        ):
            with self.assertRaises(ValueError):
                list(ios(bad, TAG))
