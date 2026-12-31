#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Alternate two decoder libraries without issuing a seek in the parent process."""

from argparse import ArgumentParser
from collections import Counter
import csv
from hashlib import sha256
import os
from pathlib import Path
import platform

from cold_seek import ATTEMPTS, check, direct, library, loaded_decoder, trial


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def providers_for(args, decoder=direct):
    plugin, version = loaded_decoder()
    providers = {"libde265": args.upstream, "libde265-rs": args.rust}
    check(not args.upstream.samefile(args.rust), "identical library")
    original = os.getenv("LD_LIBRARY_PATH", "")
    os.environ["LD_BIND_NOW"] = "1"
    env, hashes, controls = {}, {}, {}
    for provider, path in providers.items():
        check(path.name == "libde265.so.0", path)
        env[provider] = os.pathsep.join(filter(None, [str(path.absolute().parent), original]))
        os.environ["LD_LIBRARY_PATH"] = env[provider]
        check(library(args.run / "direct") == path.resolve() == library(plugin), path)
        hashes[provider] = digest(path)
        controls[provider] = decoder(args.run)
    check(len(set(hashes.values())) == 2 and len(set(controls.values())) == 1, "unpaired decoder")
    check(digest(args.source) == "a68ed4d72c8a798c845910ff29f3a356b0199342075eff446f9cc0a0ba355913", "FATE")
    os.environ["LD_LIBRARY_PATH"] = original
    return version, providers, env, hashes, controls


def main():
    parser = ArgumentParser(description=__doc__)
    for option in ("run", "source", "upstream", "rust", "output"):
        parser.add_argument("--" + option, type=Path, required=True)
    args = parser.parse_args()
    version, providers, env, hashes, controls = providers_for(args)
    paths = [args.source, *(args.run / f"switches-{m}-flat.mp4" for m in ("stsd", "hvc1", "hev1"))]
    rows = []
    for n in range(1, ATTEMPTS + 1):
        for path in paths:
            # Each trial() creates a new child. No plugin state or pipeline is shared.
            order = list(providers) if n % 2 else list(reversed(providers))
            for index, provider in enumerate(order, 1):
                os.environ["LD_LIBRARY_PATH"] = env[provider]
                status, pixels, size, mapping = trial(path)
                rows.append(dict(arch=platform.machine(), file=path.name, trial=n, position=index,
                                 target_ms=80, input_sha256=digest(path), provider=provider,
                                 decoder_sha256=hashes[provider], direct_frames=64,
                                 direct_sha256=controls[provider], decoder_plugin=version,
                                 gst=status, gst_sha256=pixels, invalid_size=size, map_error=mapping))
        print(n, Counter((r["provider"], r["gst"]) for r in rows), flush=True)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with args.output.open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
