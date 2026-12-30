#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Measure HEIC software decoder and visible canvas results independently."""

import argparse
import csv
import os
from pathlib import Path
import tempfile

from playwright.sync_api import sync_playwright
from webcodecs import HERE, ROOT, PROFILES, local_page
from web_display import display_cases, managed_nclx
from web_public import WORK, manifest, prepare, require


def exercise(args, tmp):
    assets = {
        "": "<!doctype html><title>Canvas</title>",
        "webcodecs.mjs": ROOT / "crates/heif-webcodecs/webcodecs.mjs",
        "p223_canvas.mjs": HERE / "p223_canvas.mjs",
        "heif_software.wasm": args.work / "heif_software.wasm",
    }
    samples = {s["path"]: p for s, p in prepare(manifest(), args.data, fetch=False)}
    inputs = []
    for name, path, w, h, srgb in display_cases(args, tmp, samples):
        inputs.append([name, w, h])
        assets[name + ".heic"] = path
        assets[name + ".srgb"] = srgb
        assets[name + ".p3"] = managed_nclx(srgb, 1, 12)
    require(len(inputs) == 6, "missing display cases")
    baseline = None
    with sync_playwright() as pw:
        for profile in PROFILES:
            if profile == "chromium":
                browser = pw.chromium.launch(executable_path=os.getenv("CHROMIUM"))
            else:
                prefs = {"dom.media.webcodecs.h265.enabled": True} if profile == "firefox-h265" else {}
                browser = pw.firefox.launch(firefox_user_prefs=prefs)
            try:
                page = local_page(browser, assets)
                result = page.evaluate(
                    "async cases => (await import('./p223_canvas.mjs')).run(cases)", inputs
                )
                require(len(result) == 18, "missing canvas")
                decoded = [x for x in result if x[2] == "decoder"]
                require(len(decoded) == 6 and (baseline is None or decoded == baseline), "decoder drift")
                baseline = decoded
                for row in result:
                    yield [profile, browser.version, *row]
            finally:
                browser.close()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--work", type=Path, default=ROOT / "target/webcodecs")
    p.add_argument("--fixtures", type=Path)
    p.add_argument("--data", type=Path, default=WORK / "data")
    p.add_argument("--reference", type=Path, default=WORK / "bin/reference")
    args = p.parse_args()
    args.fixtures = args.fixtures or args.work / "fixtures"
    with tempfile.TemporaryDirectory(dir=args.work) as tmp:
        rows = list(exercise(args, Path(tmp)))
    with (args.work / "p223-canvas.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(
            "profile version sample pixels requested observed changed_rgb max_error total_error".split()
        )
        writer.writerows(rows)
    print(f"{len(rows)} decoder and canvas measurements")


if __name__ == "__main__":
    main()
