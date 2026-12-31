#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run the same public client against native, browser and Node Wasm implementations."""
import argparse
import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from fixtures import HERE, ROOT, prepare


def require(ok, *details):
    if not ok:
        raise ValueError(details)


def samples(folder, source):
    prepare(folder)
    for name, file in (("colour", "rainbow-451x461.heic"), ("crop", "clap_cropped.heic")):
        shutil.copyfile(source / "tests/data" / file, folder / name)


NODE = r"""
const fs = require('node:fs')
globalThis.crypto ??= require('node:crypto').webcrypto
const factory = require(process.argv[1])
const folder = process.argv[2] + '/'
const read = name => new Uint8Array(fs.readFileSync(folder + name))
const native = process.argv[3] === 'native', rust = process.argv[4] === 'rust'
const api = factory()
require('./client.js')(api, read, require(folder + 'api.json'), native, rust)
    .then(async data => {
        if (rust && !native) data.life = await require('./lifetime.js')(factory(), read)
        console.log('RESULT=' + JSON.stringify(data))
    }).catch(e => { console.error(e); process.exitCode = 1 })
"""


def node(path, folder, native, candidate, root=None):
    env = os.environ.copy()
    if root is not None:
        env.update(LD_BIND_NOW="1", LD_LIBRARY_PATH=f"{root}:{env.get('LD_LIBRARY_PATH', '')}")
    proc = subprocess.run(["node", "-e", NODE, path, folder, "native" if native else "wasm",
                           "rust" if candidate else "original"], cwd=HERE, env=env,
                          stdout=subprocess.PIPE, check=True, text=True, timeout=150)
    return json.loads(proc.stdout.split("RESULT=")[-1])


def web(browser, path, folder, candidate):
    page = browser.new_page()
    url = "http://localhost:8419/"
    assets = {"": b"<!doctype html><title>Embind</title>", "libheif.js": path,
              "libheif.wasm": path.with_suffix(".wasm"),
              "client.js": HERE / "client.js", "lifetime.js": HERE / "lifetime.js"}
    assets.update((f.name, f) for f in folder.iterdir() if f.is_file())

    def serve(route):
        key = route.request.url.removeprefix(url)
        if key not in assets:
            return route.abort()
        body = assets[key]
        mime = "text/javascript" if key.endswith(".js") else "application/wasm" if key.endswith(".wasm") else "text/html"
        route.fulfill(body=body.read_bytes() if isinstance(body, Path) else body, content_type=mime)

    errors = []
    page.route("**/*", serve)
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    try:
        page.goto(url)
        for name in ("libheif.js", "client.js", "lifetime.js"):
            page.add_script_tag(url=url + name)
        result = page.evaluate("""async rust => {
            const read = async file => new Uint8Array(await (await fetch(file)).arrayBuffer())
            const wasmBinary = await read('libheif.wasm')
            const api = libheif({wasmBinary})
            const result = await verifyBindings(api, read, await (await fetch('api.json')).json(), false, rust)
            if (rust) result.life = await verifyLifetime(libheif({wasmBinary}), read)
            return result
        }""", candidate)
        require(not errors, errors)
        return result
    finally:
        page.close()


def digest(obj):
    return sha256(json.dumps(obj, separators=(",", ":"), sort_keys=True).encode()).hexdigest()


def verify(data, engine, build, rows):
    result = dict(data)
    if engine != "node-api" and build != "original":
        require(result.pop("life", None) == "pass", engine, "lifetime")
    require(result["entries"] == 203 and result["releases"] == 17 and len(result["rows"]) == 8, result.keys())
    require(result["av1"] == ("native" if engine == "node-api" else "11/6003"), engine, result["av1"])
    for item in result["rows"]:
        rows.append((engine, build, data["version"], data["entries"], data["releases"], data["av1"],
                     data.get("life", "-"), item["name"], item["id"], item["w"], item["h"],
                     int(item["primary"]), int(item["alpha"]), int(item["prem"]),
                     digest(item["items"]), digest(item["planes"]), item["rgba"]))
    print(engine, build, result["entries"], digest(result))
    return result


def save(file, rows):
    file.parent.mkdir(parents=True, exist_ok=True)
    with file.open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(("engine build version entries releases av1 retained sample id width height primary "
                         "alpha prem metadata yuv rgba").split())
        writer.writerows(rows)


def native(work, folder, prefix):
    rows = []
    results = []
    for build, lib in [("original", prefix / "lib"), ("rust", work / "rust")]:
        data = node(work / "node-tests/libheif.js", folder, True, build == "rust", lib)
        results.append(verify(data, "node-api", build, rows))
    require(results[0] == results[1], "native binding drift")
    save(work / "p24/p24-node.csv", rows)


def browser(work, folder):
    from playwright.sync_api import sync_playwright
    files = {"original": work / "reference/libheif.js", "rust": work / "fast/libheif.js",
             "full": work / "full/libheif.js"}
    require(len({sha256(p.with_suffix(".wasm").read_bytes()).digest() for p in files.values()}) == 3,
            "builds must be distinct")
    rows, results = [], {}
    for build, path in files.items():
        data = node(path, folder, False, build != "original")
        results[build] = verify(data, "node-wasm", build, rows)
    require(results["original"] == results["rust"], "Embind drift")
    with sync_playwright() as pw:
        for engine in ("chromium", "firefox"):
            app = getattr(pw, engine).launch(executable_path=os.getenv(engine.upper()))
            try:
                for build, path in files.items():
                    data = web(app, path, folder, build != "original")
                    require(verify(data, engine, build, rows) == results[build], engine, build)
            finally:
                app.close()
    save(work / "p24-browser.csv", rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["native", "browser"])
    parser.add_argument("work", type=Path)
    parser.add_argument("source", type=Path)
    parser.add_argument("--prefix", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        folder = Path(tmp).resolve()
        samples(folder, args.source.resolve())
        if args.mode == "native":
            native(args.work.resolve(), folder, args.prefix.resolve())
        else:
            browser(args.work.resolve(), folder)
