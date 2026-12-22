# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare actual RGB output or explicitly classified gaps on generated AVIFs."""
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
    problems = []
    for fmt, gap in [("yuv420p", None), ("yuv420p10le", "pixel depth"),
                     ("yuv444p", "AV1 configuration")]:
        sample = directory / f"{fmt}.avif"
        run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
             f"testsrc2=size=128x96:rate=1,format={fmt}", "-frames:v", "1",
             "-pix_fmt", fmt, "-c:v", "libaom-av1", "-cpu-used", "6", "-threads", "1",
             "-still-picture", "1", sample], check=True)
        expected = check_output([reference, sample, VERSION])
        actual = run([rust, sample], capture_output=True)
        if actual.returncode == 0 and expected == actual.stdout:
            print(fmt, "RGB8 identical" + (" (update known gap)" if gap else ""))
            if gap:
                problems.append(f"{fmt} now matches. Review the matrix and retire this gap.")
        elif gap and actual.returncode == 1 and actual.stderr.strip() == f'Error: Unsupported("{gap}")'.encode():
            print(fmt, "KNOWN DIFFERENCE", actual.stderr.decode().strip())
        else:
            problems.append(f"{fmt} unexpected result {actual.returncode}, {actual.stderr!r}")
    if problems:
        raise SystemExit("\n".join(problems))


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        main(Path(directory))
