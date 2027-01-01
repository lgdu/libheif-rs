#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Track each sample from the original sensor while permuting clap, irot and imir."""
from itertools import permutations
import os
from pathlib import Path
import numpy as np

from boxes import Directory, atom, clap, part, properties
from common import LIBS, WORK, check
from panels import save
from sensor import raw, verify


def move(data, order, turn, axis, left, top, annotations=()):
    doc = Directory("unci")
    doc.ftyp = atom(b"ftyp", part(data, b"ftyp"))
    props = properties(data)[1]
    operators = [atom(k, v) for _, k, v in props]
    indices = raw
    for op in order:
        if op == "C":
            h, w = indices.shape
            operators.append(clap(w - 3, h - 3, left * 2 - 3, top * 2 - 3))
            indices = indices[top:top + h - 3, left:left + w - 3]
        elif op == "M":
            operators.append(atom(b"imir", bytes([axis])))
            indices = np.flip(indices, axis=axis)
        else:
            operators.append(atom(b"irot", bytes([turn])))
            indices = np.rot90(indices, turn)
    doc.add(1, b"unci", part(data, b"mdat"), operators,
            essential=[i for i, (j, _, _) in enumerate(props) if j & 128])
    for i, payload in enumerate(annotations, 2):
        doc.add(i, b"rgan", payload)
        doc.link(b"cdsc", i, 1)
    return doc.encode(), indices


def main():
    LIBS["upstream"] = Path(os.environ["P235_UNC"])
    rows = []
    for method, x, y in [("raw", 0, 1), ("deflate", 2, 2), ("zlib", 1, 0), ("brotli", 3, 3)]:
        data = (WORK / f"sensor-4-{method}.heif").read_bytes()
        for order in map("".join, permutations("CMR")):
            for turn in range(4):
                for axis in (0, 1):
                    name = f"coord-{method}-{order}-{turn}-{axis}.heif"
                    file, indices = move(data, order, turn, axis, x, y)
                    (WORK / name).write_bytes(file)
                    values = verify(name, 0, -1, -1, indices, turn)
                    rows.append([method, x, y, order, turn, axis, *values])
    check(len(rows) == 192, len(rows))
    save("sensor", "compression x y order turn mirror samples expected_phase upstream_phase "
         "upstream_defects upstream_nuc rewritten_readers", rows)


if __name__ == "__main__":
    main()
