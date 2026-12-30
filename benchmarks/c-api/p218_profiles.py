# SPDX-License-Identifier: LGPL-3.0-or-later
"""Shared pinned displays for the Linux and macOS device probes."""
from hashlib import sha256
import json
from pathlib import Path
import sys
import tempfile
from urllib.parse import quote

from p182_grid import require

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from pinned_input import fetch


def inputs(cache, download):
    refs = json.loads((HERE / "p218_profiles.json").read_text())
    cache.mkdir(parents=True, exist_ok=True)
    for row in refs:
        label = row["id"]
        key = row["kind"]
        remote = row["remote"]
        path = cache / (label + Path(remote).suffix)
        if not path.is_file() and download:
            require(row["src"] in ("hughsie/colord", "eoyilmaz/displaycal-py3"), "unexpected source")
            url = f"https://raw.githubusercontent.com/{row['src']}/{row['commit']}/{quote(remote)}"
            with tempfile.TemporaryDirectory(dir=cache) as stage:
                tmp = Path(stage) / "download"
                fetch(url, tmp, 4 << 20)
                require(sha256(tmp.read_bytes()).hexdigest() == row["sha256"], "invalid reference data")
                tmp.replace(path)
        require(sha256(path.read_bytes()).hexdigest() == row["sha256"], f"wrong {label} profile")
        yield label, key, path
