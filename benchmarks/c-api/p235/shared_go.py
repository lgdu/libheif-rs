# SPDX-License-Identifier: LGPL-3.0-or-later
"""Keep upstream's Go wrappers and extend only this test package with two C hooks."""

from hashlib import sha256
from itertools import product
import os
from pathlib import Path
import shutil
import subprocess
from common import CODECS, LIBS, ROOT, WORK, check, save
from owners import prepare


def main():
    prepare()
    src = Path(os.environ.get("LIBHEIF_SOURCE", ROOT / "target/libheif-bench/libheif-1.23.7")).resolve()
    go = WORK / "gopath/go/heif"
    go.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src / "go/heif/heif.go", go / "heif.go")
    for name in ("lifetime_test.go", "cancel_test.go", "cancel_bridge.go"):
        shutil.copyfile(ROOT / "bindings/go" / name, go / name)
    env = dict(
        os.environ,
        GO111MODULE="off",
        CGO_ENABLED="1",
        GOPATH=str(WORK / "gopath"),
        HEIF_PROGRESS_INPUT=str(WORK),
        PKG_CONFIG_PATH=f"{LIBS['upstream']}/pkgconfig:{os.getenv('PKG_CONFIG_PATH', '')}",
    )
    exe = WORK / "go-cancel"
    subprocess.run(
        ["go", "test", "-race", "-tags=heif_callbacks", "-c", "-o", exe],
        env=env,
        cwd=go,
        check=True,
        timeout=300,
    )
    plane = bytes(
        32 + 64 * (x % 64 // 32) + 128 * (y % 64 // 32) for y in range(116) for x in range(126)
    )
    expected = [sha256(plane[::step] * 2).hexdigest() for step in (1, -1)]
    rows = []
    for side, directory in LIBS.items():
        for threads in (1, 4):
            pending = set(product(("false", "true"), range(2), (1, 4, 5, 8)))
            runtime = dict(
                env,
                GOMAXPROCS=str(threads),
                LD_LIBRARY_PATH=f"{directory}:{env.get('LD_LIBRARY_PATH', '')}",
                LD_BIND_NOW="1",
            )
            result = subprocess.run(
                [exe, "-test.v", "-test.run=^TestMixedCancel$", "-test.timeout=150s"],
                text=True,
                check=True,
                stdout=subprocess.PIPE,
                timeout=160,
                env=runtime,
            )
            for line in result.stdout.splitlines():
                if not line.startswith("shared,"):
                    continue
                _, pinned, index, poll, peer, retry = line.split(",")
                which = int(index)
                pending.remove((pinned, which, int(poll)))
                check(retry == expected[which] and peer == expected[1 - which], side, line)
                rows.append(
                    [
                        side,
                        threads,
                        "pinned" if pinned == "true" else "copy",
                        CODECS[which],
                        poll,
                        peer,
                        retry,
                    ]
                )
            check(not pending, pending)
    save("go", "library gomaxprocs input canceled poll peer_sha256 retry_sha256", rows)


if __name__ == "__main__":
    main()
