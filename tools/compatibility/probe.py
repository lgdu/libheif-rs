# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare RGB8 with the upstream C API across AVIF depths and sampling layouts."""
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
    for fmt in ("gray", "gray10le", "gray12le",
                "yuv420p", "yuv420p10le", "yuv420p12le",
                "yuv422p", "yuv422p10le", "yuv422p12le",
                "yuv444p", "yuv444p10le", "yuv444p12le"):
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
        if not fmt.startswith("yuv420"):
            # Only these generated fixtures are used here. The chroma
            # position has no matching bitstream field outside AV1 4:2:0.
            data = bytearray(sample.read_bytes())
            flags = data.index(b"av1C") + 6
            for position in range(4):
                data[flags] = (data[flags] & ~3) | position
                sample.write_bytes(data)
                if check_output([reference, sample, VERSION]) != expected:
                    raise SystemExit(f"{fmt} reference changed for position {position}")
                result = run([rust, sample], capture_output=True)
                if position == 3:
                    if result.returncode != 1 or b"reserved chroma position" not in result.stderr:
                        raise SystemExit(f"{fmt} review reserved chroma position behavior")
                elif result.returncode or result.stdout != expected:
                    raise SystemExit(f"{fmt} RGB8 mismatch for position {position}")
            print(fmt, "positions 0-2 identical, reserved 3 rejected only by Rust")


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        main(Path(directory))
