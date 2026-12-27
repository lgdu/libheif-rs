#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check the relocated Linux SDKs against a pinned commit without loading their libraries."""
import argparse
import csv
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import tarfile
from tempfile import TemporaryDirectory


def require(condition, msg):
    if not condition:
        raise ValueError(msg)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def inspect_elf(data, linked):
    # Do not load a foreign architecture or depend on its shared libraries.
    with TemporaryDirectory() as tmp:
        image = Path(tmp) / "libheif.so.1"
        image.write_bytes(data)
        dynamic = subprocess.check_output(["readelf", "-dW", image], text=True)
        symbols = subprocess.check_output(["readelf", "--dyn-syms", "-W", image], text=True)
    require(re.findall(r"\(SONAME\).*?\[([^]]+)\]", dynamic) == ["libheif.so.1"], "SONAME mismatch")
    require(set(re.findall(r"\(NEEDED\).*?\[([^]]+)\]", dynamic)) == linked, "NEEDED mismatch")
    with (Path(__file__).resolve().parents[2] / "docs/c-abi-symbols.csv").open() as stream:
        baseline = {r["name"]: (r["elf_type"], r["binding"], r["visibility"], r["object_bytes"])
                    for r in csv.DictReader(stream)}
    require(len(baseline) == 466, "unexpected reference ABI")
    seen = set()
    for line in symbols.splitlines():
        fields = line.split()
        if len(fields) < 8 or fields[6] == "UND" or not fields[7].startswith("heif_"):
            continue
        _, _, size, kind, binding, visibility, _, name = fields[:8]
        signature = kind, binding, visibility, size if kind == "OBJECT" else ""
        require(name not in seen and baseline.get(name) == signature, f"unexpected export {name}")
        seen.add(name)
    require(seen == baseline.keys(), "missing public symbols")
    return len(seen)


def verify(path, arch, commit, p17=False):
    base = f"libheif-rs-p13-linux-{arch}"
    files = {}
    links = {}
    with tarfile.open(path, 'r:gz') as archive:
        total = 0
        for item in archive:
            if item.isdir():
                continue
            name = item.name.removeprefix(base + "/")
            require(name != item.name and not set(name.split('/')) & {'', '.', '..'}
                    and name not in files and name not in links, item.name)
            if item.issym():
                links[name] = item.linkname
                continue
            total += item.size
            require(item.isfile() and total <= 64 << 20, item.name)
            files[name] = archive.extractfile(item).read()
    require(links == {"lib/libheif.so": "libheif.so.1"}, "unexpected library links")
    checksum = files.pop("SHA256SUMS").decode().splitlines()
    expected = {digest(data) + "  ./" + name for name, data in files.items()}
    require(len(checksum) == len(expected) and set(checksum) == expected, "file digest mismatch")
    require(files["COMMIT"].decode().strip() == commit, "wrong source revision")
    require(all(files[name] for name in ["LICENSE", "COPYING", "COPYING.libheif", "p139.c",
            "include/libheif/heif.h", "lib/pkgconfig/libheif.pc", "BUILD.txt"]), "SDK metadata")
    so = files["lib/libheif.so.1"]
    require(so[:6] == b'\x7fELF\x02\x01' and int.from_bytes(so[18:20], 'little') ==
            {"x86_64": 62, "aarch64": 183}[arch], "ELF architecture")
    linked = set(re.findall(r'Shared library: \[([^\]]+)\]', files["NEEDED"].decode()))
    exports = inspect_elf(so, linked)
    deps = files["DEPENDENCIES.sha256"].decode().splitlines()
    require(all(re.fullmatch(r'[a-f0-9]{64}  [^/ ]+', line) for line in deps), "dependency manifest")
    present = {line.split()[1] for line in deps}
    # The dynamic loader has an absolute path in ldd and no => mapping.
    missing = {x for x in linked - present if not x.startswith("ld-linux-")}
    require(not missing and {"libde265", "libx265", "libdav1d", "libaom"} <=
            {name.split(".so")[0] for name in linked}, f"dynamic dependencies {missing or linked}")
    if p17:
        lock = json.loads(files['packages.lock'])
        require(lock['arch'] == {'aarch64': 'arm64', 'x86_64': 'amd64'}[arch], 'package architecture')
        require(set(lock['shared']) == present and lock['shared']['libde265.so.0'] ==
                'libde265-1.1.3.tar.gz', 'missing library provider')
        pins = dict(line.split('=', 1) for line in lock['apt'])
        require(all(pins.get(owner) or owner in lock['archives'] for owner in lock['shared'].values()),
                'unversioned provider')
        require(len(pins) == len(lock['apt']) and all(pins.values()) and
                {'libx265-dev', 'libaom-dev', 'libdav1d-dev'} <= {p.split(':')[0] for p in pins},
                'missing development packages')
        require(lock['cargo_lock'].encode() in files['BUILD.txt'] and
                lock['rustc'].encode() in files['BUILD.txt'] and files['p171_rebuild.py'] and
                files['p171_select.c'], 'incomplete SDK')
    return [commit, arch, path.name, digest(path.read_bytes()), digest(so), exports, len(files),
            len(deps), " ".join(sorted(linked))]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--p17", action="store_true", help="require the dependency lock and decoder example")
    opts = parser.parse_args()
    require(re.fullmatch("[0-9a-f]{40}", opts.commit), "expected a full commit ID")
    out = io.StringIO()
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow("commit arch file tar_sha256 library_sha256 stable_exports checked_files resolved_dependencies needed".split())
    for arch in ("aarch64", "x86_64"):
        writer.writerow(verify(opts.directory / f"libheif-rs-p13-linux-{arch}.tar.gz", arch, opts.commit, opts.p17))
    if opts.check:
        require(opts.output.read_bytes() == out.getvalue().encode(), "archived candidate checks changed")
    else:
        opts.output.write_bytes(out.getvalue().encode())
