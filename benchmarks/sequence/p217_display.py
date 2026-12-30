#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run local-only browser memory/consumer checks with the two release modules."""

import argparse
import csv
import os
from pathlib import Path

from playwright.sync_api import sync_playwright
from webcodecs import HERE, PROFILES, ROOT, local_page


def exercise(work):
    assets = {
        "": "<!doctype html><title>Local display checks</title>",
        "p217_display.mjs": HERE / "p217_display.mjs",
        "webcodecs.mjs": ROOT / "crates/heif-webcodecs/webcodecs.mjs",
    }
    for name in ("heif_webcodecs.wasm", "heif_software.wasm"):
        assets[name] = work / name
    for name in ("sequence24.heic", "srgb8.heic"):
        assets[name] = work / "fixtures" / name
    rows = []
    with sync_playwright() as pw:
        for profile in PROFILES:
            if profile == "chromium":
                browser = pw.chromium.launch(executable_path=os.getenv("CHROMIUM"))
            else:
                prefs = {"dom.media.webcodecs.h265.enabled": True} if profile == "firefox-h265" else {}
                browser = pw.firefox.launch(firefox_user_prefs=prefs)
            try:
                page = local_page(browser, assets)
                result = page.evaluate("""async () => Promise.race([
                    import('./p217_display.mjs').then(m => m.run()),
                    new Promise((_,reject) => setTimeout(() => reject(Error('stalled consumer')), 60000))
                ])""")
                if result[3:6] != [24, 48, 1] or (rows and result[-1] != rows[0][-1]):
                    raise ValueError(f"unexpected frames or RGBA digest {profile} {result}")
                print(profile, browser.version, *result, flush=True)
                rows.append([profile, browser.version, *result])
            finally:
                browser.close()
    with (work / "display.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow("browser version native still retry frames grows cancellations rgba_sha256".split())
        writer.writerows(rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=ROOT / "target/webcodecs")
    exercise(parser.parse_args().work)
