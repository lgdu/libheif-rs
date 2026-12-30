# SPDX-License-Identifier: LGPL-3.0-or-later
import unittest

from p225_apple import counts

LOAD = """File: library
Arch: aarch64
MinVersion {
  Cmd: LC_BUILD_VERSION
  Platform: ios
  Version: 14.0
}
"""
LEGACY = (
    LOAD.replace("LC_BUILD_VERSION", "LC_VERSION_MIN_IPHONEOS")
    .replace("14.0", "10.0")
    .replace("  Platform: ios\n", "")
)
ASM = "File: libheif.a(cpuid.obj)\nArch: x86_64\n"


class PlatformCommands(unittest.TestCase):
    def test_correct_arch_does_not_imply_correct_platform(self):
        self.assertEqual(counts(LOAD, "ios", "arm64", "shared")["objects"], 1)
        for wrong in (
            LOAD.replace("ios", "iossimulator"),
            LOAD.replace("aarch64", "x86_64"),
            LOAD.replace("14.0", "15.0"),
            LOAD + LOAD,
            LEGACY,
            "",
        ):
            with self.assertRaises(ValueError):
                counts(wrong, "ios", "arm64", "shared")

    def test_legacy_ios_library_members(self):
        self.assertEqual(
            counts(LOAD + LEGACY, "ios", "arm64", "static"),
            dict(objects=2, tagged_ios14=1, legacy_ios10=1, untagged_asm=0),
        )
        with self.assertRaises(ValueError):
            counts(LEGACY, "ios-sim", "arm64", "static")

    def test_untagged_asm_only_for_intel_simulator_static_library(self):
        self.assertEqual(counts(ASM, "ios-sim", "x86_64", "static")["untagged_asm"], 1)
        for bad in (ASM.replace("cpuid.obj", "cpuid.o"), ASM + "MinVersion {\n}\n"):
            with self.assertRaises(ValueError):
                counts(bad, "ios-sim", "x86_64", "static")
        with self.assertRaises(ValueError):
            counts(ASM, "ios-sim", "x86_64", "shared")
        with self.assertRaises(ValueError):
            counts(ASM.replace("x86_64", "aarch64"), "ios", "arm64", "static")
