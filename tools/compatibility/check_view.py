#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise a generated offline inventory, including the filtered CSV download."""
import argparse
import csv
from pathlib import Path
import re

from playwright.sync_api import sync_playwright

DOCS = Path(__file__).resolve().parents[2] / "docs"


def read(path):
    with path.open(newline="", encoding="utf-8-sig") as f:
        return list(csv.DictReader(f))


def check(engine, page, html, rows):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.set_default_timeout(12000)
    page.set_content(html)

    def expect(n):
        label = page.locator("#total").inner_text()
        if not re.search(r"\b" + str(n) + r"\s*条$", label):
            raise ValueError((engine, label, n, errors))

    expect(len(rows))
    for key, field, value in [("added", "实现", "已实现"), ("completed", "验证", "已验证")]:
        updated = [r for r in rows if r["P25.0 " + field] != value and r[field + "状态"] == value]
        page.locator(f'#cards button[data-kind="{key}"]').click()
        expect(len(updated))
        if updated:
            with page.expect_download() as download:
                page.locator("#export").click()
            if read(download.value.path()) != updated:
                raise ValueError(f"{engine}: wrong CSV for {key}")

    page.select_option("#change", "changed")
    expect(sum(any(r["P25.0 " + k] != r[k + "状态"] for k in ("实现", "验证")) for r in rows))
    page.select_option("#change", "regressed")
    expect(sum(any(r["P25.0 " + k] == "已" + k and r[k + "状态"] != "已" + k
                   for k in ("实现", "验证")) for r in rows))
    page.select_option("#change", "previous")
    expect(sum(r["P23 实现"] == "部分实现" for r in rows))
    page.click("#clearFilters")
    page.click('[data-reason="真机待验证"]')
    expect(sum(bool(r["真机待验证"]) for r in rows))
    page.select_option("#table", "api")
    page.select_option("#abi", "stable")
    expect(466)
    page.select_option("#abi", "desktop")
    expect(465)
    page.fill("#query", "heif_context_alloc")
    expect(1)
    if page.locator('#body a[href*="/p24/p24-direct-"]').count() != 5:
        raise ValueError("missing desktop ABI reports")
    if not page.locator('#body a[href$="/p25/desktop.csv"]').count():
        raise ValueError("missing candidate ABI summary")
    page.click("#clearFilters")
    page.set_viewport_size({"width": 390, "height": 844})
    page.fill("#query", "F021")
    expect(1)
    if not page.locator("#f021").is_visible() or page.evaluate(
            "document.documentElement.scrollWidth > window.innerWidth"):
        raise ValueError("narrow screen overflow or ID search failed")
    if errors:
        raise RuntimeError(errors)
    print(f"{engine}: verified filters, source links, mobile layout and CSV")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("page", type=Path)
    parser.add_argument("--chromium", help="Use the local Chromium executable instead of the bundled browser")
    args = parser.parse_args()
    with sync_playwright() as pw:
        for name in ("chromium", "firefox"):
            options = {"executable_path": args.chromium} if name == "chromium" and args.chromium else {}
            browser = getattr(pw, name).launch(**options)
            try:
                check(name, browser.new_page(offline=True), args.page.read_text(encoding="utf-8"),
                      read(DOCS / "feature-audit.csv"))
            finally:
                browser.close()
