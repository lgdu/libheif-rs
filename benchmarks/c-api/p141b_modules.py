# SPDX-License-Identifier: LGPL-3.0-or-later
"""Register the five installed upstream modules with distinct IDs and cross-read sequences."""
import argparse
import csv
import os
from pathlib import Path
import subprocess
import tempfile


def exercise(args, tmp):
    client = tmp / "client"
    loader = os.environ.get("LD_LIBRARY_PATH", "")
    subprocess.run(["cc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function",
                    "-fPIC", f"-I{args.prefix}/include", Path(__file__).with_suffix(".c"),
                    f"-L{args.prefix}/lib", "-lheif", "-ldl", f"-Wl,-rpath-link,{args.prefix}/lib:{loader}",
                    "-o", client], check=True)
    providers = {"original": args.original.resolve(strict=True), "rust": args.rust.resolve(strict=True)}
    for name, library in providers.items():
        (tmp / name).mkdir()
        (tmp / name / "libheif.so.1").symlink_to(library)

    def run(name, plugin, group, path):
        env = dict(os.environ, LD_LIBRARY_PATH=f"{tmp / name}:{loader}")
        binary = args.modules / f"libheif-{plugin}.so"
        return subprocess.check_output([client, providers[name], binary, str(group), path],
                                       text=True, env=env, timeout=60).strip()

    for encoder, decoders in [("aomenc", ["aomdec", "dav1d"]), ("x265", ["libde265"])]:
        for group, gop in enumerate(["intra", "low-delay", "unrestricted"]):
            pixels = None
            for writer in providers:
                path = tmp / f"{writer}-{encoder}-{group}.mp4"
                run(writer, encoder, group, path)
                first = None
                for decoder in decoders:
                    for reader in providers:
                        frames = run(reader, decoder, group, path).split()
                        durations, hashes = zip(*(s.split(".") for s in frames))
                        if first is None:
                            first = frames
                        if pixels is None:
                            pixels = hashes
                        # Upstream unrestricted x265 can store stts in coded
                        # order. Compare both readers against the same file.
                        expected = list(range(40, 48))
                        times = list(map(int, durations))
                        if writer == "original" and encoder == "x265" and group == 2:
                            times.sort()
                        if times != expected or first != frames or pixels != hashes:
                            raise ValueError((writer, encoder, gop, reader, first, frames))
                        yield [writer, encoder, gop, reader, decoder, " ".join(frames)]


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ("prefix", "original", "rust", "modules", "output"):
        cli.add_argument("--" + key, type=Path, required=True)
    args = cli.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        rows = list(exercise(args, Path(folder)))
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="") as f:
        table = csv.writer(f, lineterminator="\n")
        table.writerow(["writer", "encoder", "gop", "reader", "decoder", "duration_yuv"])
        table.writerows(rows)
    print(f"Upstream modules: {len(rows)} sequence reads, {len(rows)*8} frames")
