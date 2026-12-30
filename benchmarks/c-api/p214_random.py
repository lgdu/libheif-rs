# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare the local RGB16 target probe with Little CMS on random BT.2020 inputs."""
import csv
from hashlib import sha256
from pathlib import Path
import sys
import subprocess

import numpy as np

from p214_icc import lcms, codes


if len(sys.argv) != 2:
    raise SystemExit("usage: p214_random.py path/to/p214-random")

out = csv.writer(sys.stdout, lineterminator="\n")
out.writerow(["profile", "profile_sha256", "intent", "seed", "input_sha256", "lcms",
              "pixels", "components", "over_4", "max_delta_rgb16", "mean_abs_rgb16"])
rgb = np.random.default_rng(214).integers(0, 65536, size=(150000, 3), dtype="<u2")
for name in ("CineonLog_M.icc", "sRGB.icc"):
    profile = Path("/usr/share/color/icc") / name
    data = subprocess.run([sys.argv[1], str(profile)], input=rgb.tobytes(),
                          stdout=subprocess.PIPE, check=True)
    rust = np.frombuffer(data.stdout, dtype="<u2").astype(int)
    assert len(rust) == rgb.size
    control, version = lcms(rgb.reshape(-1).tolist(), profile, 0, False)
    error = abs(rust - codes(control))
    out.writerow([name, sha256(profile.read_bytes()).hexdigest(), 0, 214,
                  sha256(rgb.tobytes()).hexdigest(), version, len(rgb), len(error),
                  int((error > 4).sum()), error.max(), round(error.mean(), 9)])
