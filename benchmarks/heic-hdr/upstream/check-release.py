#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Audit plain release reference headers, flags and ELF linkage (Linux)."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys

base = Path(__file__).resolve().parent
root = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else base / "checkout"
de_dir = base / "de265-install"
bin_dir = root / "target/libheif-bench"
heif = bin_dir / "install/lib/libheif.so"
de265 = de_dir / "lib/libde265.so"
worker = bin_dir / "heif-worker"
env = dict(os.environ, LD_LIBRARY_PATH=str(de_dir / "lib"))


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check(test, error):
    if not test:
        raise ValueError(error)


def command(args, **kw):
    return subprocess.check_output(args, text=True, env=env, **kw)


def args_for(commands, name):
    record, = [e for e in commands if Path(e["file"]).name == name]
    return record, shlex.split(record["command"])


check(digest(base / "libde265-1.1.3.tar.gz") == "554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905", "libde265 source checksum")
check(digest(bin_dir / "libheif-1.23.7.tar.gz") == "f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475", "libheif source checksum")
de_cc = json.loads((base / "de265-build/compile_commands.json").read_text())
heif_cc = json.loads((bin_dir / "build/compile_commands.json").read_text())
plugin, invocation = args_for(heif_cc, "decoder_libde265.cc")
source = invocation[:invocation.index("-o")] + ["-E", "-dM", plugin["file"]]
macros = command(source, cwd=plugin["directory"])
check('#define LIBDE265_VERSION "1.1.3"' in macros, "stale libde265 headers")
check("-O3" in invocation and "-DNDEBUG" in invocation, "libheif release")
_, de_args = args_for(de_cc, "de265.cc")
check("-O3" in de_args and "-DNDEBUG" in de_args, "libde265 release")
simd = sorted(set(i for s in de_cc for i in shlex.split(s["command"]) if i.startswith(("-mavx", "-msse", "-mssse"))))
linked = command(["ldd", str(worker)])
for prefix, obj in (("libheif", heif), ("libde265", de265)):
    actual = re.search(r"\b" + prefix + r"\.so(?:\.\d+)* => (\S+)", linked)
    check(actual and Path(actual.group(1)).samefile(obj), f"Wrong {prefix} resolution")
check("libheif-meter" not in linked, "worker is instrumented")
d = ctypes.CDLL(str(de265))
d.de265_get_version.restype = ctypes.c_char_p
check(d.de265_get_version() == b"1.1.3" and d.de265_get_version_number() == 0x01010300, "libde265 runtime")
h = ctypes.CDLL(str(heif))
h.heif_get_version.restype = ctypes.c_char_p
check(h.heif_get_version() == b"1.23.7", "libheif runtime")
info = command([str(worker), "info"])
check("1.23.7" in info and "1.1.3" in info, info)
print(json.dumps({
    "release_archives": {f.name: digest(f) for f in [base / "libde265-1.1.3.tar.gz", bin_dir / "libheif-1.23.7.tar.gz"]},
    "compiler": command(["c++","--version"]).splitlines()[0],
    "versions": {"libheif": "1.23.7", "libde265": "1.1.3", "plugin_libde265_headers": "1.1.3"},
    "flags": ["-O3", "-DNDEBUG"], "simd_flags_present": simd,
    "worker_info": info.strip(),
    "runtime_files": {f.resolve().name: digest(f) for f in [worker, heif, de265]},
    "resolution": "ldd and runtime API matched, no libheif-meter"
}, indent=2))
