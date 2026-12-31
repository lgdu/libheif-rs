#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Separate playback capability claims, decoded frames and explicit Wasm results."""

import argparse
import csv
import hashlib
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
from pathlib import Path
import sys
from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from webcodecs import PROFILES  # noqa: E402


# Playwright's page-level interception does not see every Firefox Worker
# subrequest. Serve only the explicit test inputs on an ephemeral loopback port.
@contextmanager
def local_assets(assets):
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            body = assets.get(self.path.removeprefix("/"))
            if body is None:
                self.send_error(404)
                return
            mime = "text/javascript" if self.path.endswith(".mjs") else "application/octet-stream"
            data = body.read_bytes() if isinstance(body, Path) else body.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html" if self.path == "/" else mime)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}/"
        finally:
            server.shutdown()
            thread.join()


def check(args):
    assets = {"": "<!doctype html><title>Parameter updates</title>", "worker.mjs": HERE / "worker.mjs"}
    assets["lifetime.mjs"] = HERE / "lifetime.mjs"
    for name in ("webcodecs.mjs", "heif_webcodecs.wasm", "heif_software.wasm"):
        assets[name] = args.work / name
    for i in range(4):
        for suffix in ("rgba", "yuv"):
            name = f"base-{i}.{suffix}"
            assets[name] = args.run / name
    cases = []
    for series, count in (("pair", 4), ("switches", 12)):
        for mode in ("hvc1", "hev1"):
            for split in ("flat", "time", "sync"):
                name = f"{series}-{mode}-{split}.mp4"
                assets[name] = args.run / name
                cases.append(dict(name=name, count=count))
    hashes = [hashlib.sha256((args.run / f"base-{i}.rgba").read_bytes()).hexdigest() for i in range(4)]
    rows, cycles = [], []
    with local_assets(assets) as url, sync_playwright() as pw:
        for profile in PROFILES:
            prefs = {"dom.media.webcodecs.h265.enabled": True} if profile == "firefox-h265" else {}
            browser = (
                pw.chromium.launch(executable_path=args.chromium, args=["--js-flags=--expose-gc"])
                if profile == "chromium"
                else pw.firefox.launch(firefox_user_prefs=prefs)
            )
            with browser:
                page = browser.new_page()
                page.on(
                    "console", lambda m: print(profile, m.text, flush=True) if m.type == "info" else None
                )
                page.goto(url)
                result, pairs = page.evaluate(
                    """
                data => new Promise((resolve, reject) => {
                  const worker = new Worker('./worker.mjs', { type: 'module' });
                  const stop = setTimeout(() => reject(new Error('worker timed out')), 120000);
                  worker.onmessage = ({data}) => {
                    if (data.progress) { console.info(data.progress); return; }
                    clearTimeout(stop);
                    worker.terminate();
                    if (data.error) reject(new Error(data.error)); else resolve(data.rows);
                  };
                  worker.onerror = e => reject(new Error(e.message + ' ' + e.filename));
                  worker.postMessage(data);
                })""",
                    dict(cases=cases, hashes=hashes),
                )
                if len(pairs) != 4 or (profile == "chromium" and any(not row[-5] for row in pairs)):
                    raise ValueError((profile, pairs))
                cycles.extend([profile, browser.version, *pair] for pair in pairs)
                for case, row in zip(cases, result, strict=True):
                    name, count, config, packets, *outcome = row
                    assert name == case["name"] and count == case["count"] // 2
                    # hvcC array completeness may be normalized. The actual coded pictures
                    # delivered to the browser must be identical after every remux.
                    assert packets.split() == result[0][3].split() * (count // 2)
                    assert config.split() == config.split()[:2] * (count // 2)
                    assert len(set(config.split())) == 2
                    rows.append(
                        [
                            profile,
                            browser.version,
                            name,
                            count,
                            hashlib.sha256(config.encode()).hexdigest(),
                            hashlib.sha256(packets.encode()).hexdigest(),
                            *outcome,
                        ]
                    )
                    print(profile, name, *outcome, flush=True)
    with args.output.with_name("p232-lifetime.csv").open("w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(
            (
                "profile version stage victim left_chunks left_frames left_returns left_transfers "
                "left_capacity right_chunks right_frames right_returns right_transfers right_capacity "
                "listeners forced_gc memories freed_memories output_views freed_views"
            ).split()
        )
        w.writerows(cycles)
    with args.output.open("w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(
            (
                "profile version file segments configuration_digest access_unit_digest "
                "claim native native_frames native_formats software_frames fragment_frames "
                "frames_before_cancel wasm_peak_capacity native_replay native_changed_values native_max_delta "
                "native_surface native_matrix native_range raw_to_canvas"
            ).split()
        )
        w.writerows(rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("work", "run", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--chromium")
    check(parser.parse_args())
