# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare RGB8 with the upstream C API for all four supported AVIF formats."""
from pathlib import Path
from subprocess import check_output, run
from tempfile import TemporaryDirectory

from catalog import ROOT, VERSION


def main(directory):
    install = ROOT / "target/libheif-bench/install"
    reference = directory / "reference"
    rust = ROOT / "target/release/examples/decode"
    run(["cc", "-Wall", "-Werror", Path(__file__).with_name("decode.c"),
         "-I" + str(install / "include"), "-L" + str(install / "lib"),
         "-Wl,-rpath," + str(install / "lib"), "-lheif", "-o", reference], check=True)
    for fmt in ("yuv420p", "yuv420p10le", "yuv444p", "yuv444p10le"):
        sample = directory / f"{fmt}.avif"
        run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
             f"testsrc2=size=128x96:rate=1,format={fmt}", "-frames:v", "1",
             "-pix_fmt", fmt, "-c:v", "libaom-av1", "-cpu-used", "6", "-threads", "1",
             "-still-picture", "1", sample], check=True)
        expected = check_output([reference, sample, VERSION])
        actual = check_output([rust, sample])
        if expected != actual:
            raise SystemExit(f"{fmt} RGB8 mismatch")
        print(fmt, "RGB8 identical")


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        main(Path(directory))
