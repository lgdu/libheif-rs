#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Collect dependency notices in both SDK formats."""
from pathlib import Path
import sys
import shutil

root = Path(sys.argv[1])
dest = root / "notices"
version = (root / "VERSION").read_text().strip()
revision = (root / "COMMIT").read_text().strip()
components = [f"libheif-rs-{version}", "libde265-rs-0.1.2", "libheif-1.23.7",
              "libaom-3.13.1", "dav1d-1.5.3"]
for name in components + sorted("vendor/"+x.name for x in (root / "vendor").iterdir()):
    path = root / name
    target = dest / path.name
    target.mkdir(parents=True, exist_ok=True)
    for file in path.iterdir():
        if file.is_file() and file.name.startswith(("LICENSE", "COPYING", "NOTICE", "PATENTS", "AUTHORS")):
            shutil.copyfile(file, target / file.name)
    if name == "vendor/alloc-stdlib-0.2.4":
        # Both crates live in the same BSD-3-Clause repository.
        shutil.copyfile(root / "vendor/alloc-no-stdlib-2.0.4/LICENSE", target / "LICENSE")
    if not any(target.iterdir()):
        raise ValueError(f"No license for {name}")
for file in (root / "libaom-3.13.1/third_party").glob("*/LICENSE*"):
    if file.is_file():
        rel = file.relative_to(root)
        (dest / rel.parent).mkdir(parents=True, exist_ok=True)
        shutil.copyfile(file, dest / rel)
notice = Path(__file__).with_name("NOTICE.txt").read_text()
if revision != "01c85ceff4198390a5a6677d9bde9c36bb3ab548":
    notice = notice.replace("releases/tag/v0.2.0", "tree/" + revision)
    notice = notice.replace("v0.2.0 mobile SDK", f"v{version} mobile SDK")
(dest / "NOTICE.txt").write_text(notice)
shutil.copyfile(Path(__file__).with_name("inputs.sha256"), dest / "inputs.sha256")
