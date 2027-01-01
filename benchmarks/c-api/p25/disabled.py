# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay two upstream assertions without editing the original test tree."""
from hashlib import sha256
from pathlib import Path
import os
import subprocess
import sys

from records import save

SHA = "107c92b34fa3575abd95eb4630477de4d29a1272a2eaaedb38248a55db1caed3"


def run(source, prefix, library, work):
    data = (source / "tests/encode.cc").read_bytes()
    if sha256(data).hexdigest() != SHA:
        raise ValueError("Re-audit upstream tests/encode.cc")
    lines = data.decode().splitlines(keepends=True)
    assert lines[85].strip() == "#if 0" and lines[103].strip() == "#endif"
    license_text = data.decode().split("*/", 1)[0] + "*/\n"
    for name, first, end in (("helpers", 36, 85), ("cases", 87, 103)):
        text = f'#line {first} "tests/encode.cc"\n' + "".join(lines[first-1:end])
        (work / (name + ".inc")).write_text(license_text + text)
    client = work / "disabled"
    subprocess.run(["c++", "-std=c++17", "-O2", "-Wall", "-Wextra", "-Werror",
                    "-Wno-missing-field-initializers", "-I", work, "-I", prefix / "include",
                    Path(__file__).with_suffix(".cc"), prefix / "lib/libheif.so.1",
                    "-Wl,-rpath-link," + os.environ["LD_LIBRARY_PATH"], "-o", client], check=True)
    for side, lib in (("libheif", prefix / "lib"), ("rust", library)):
        env = dict(os.environ, LD_LIBRARY_PATH=f"{lib}:{os.environ['LD_LIBRARY_PATH']}")
        env.pop("LD_PRELOAD", None)
        loaded = subprocess.check_output(["ldd", client], env=env, text=True)
        path, = [line.split()[2] for line in loaded.splitlines() if "libheif.so" in line]
        if not (lib / "libheif.so.1").samefile(path):
            raise ValueError("Wrong shared library")
        results = subprocess.check_output([client], env=env, text=True, timeout=90).splitlines()
        if results != [f"{line},{i},ok" for i in range(3) for line in (87, 96)]:
            raise ValueError(results)
        for s in results:
            line, index, status = s.split(",")
            yield (line, "Create images" if line == "87" else "Encode HDR", side,
                   ["zero", "maximum", "gradient"][int(index)], 256, 256, "RRGGBB_BE", 10, status, SHA)


if __name__ == "__main__":
    save("disabled", "line name provider pixels width height chroma depth result upstream_sha256",
         run(*(Path(p).resolve() for p in sys.argv[1:])))
