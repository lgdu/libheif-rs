#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile the Linux P23 panels by observation identity and reproducible content."""

import argparse
from hashlib import sha256
import json
from pathlib import Path

from p219_report import ARCHES, DOCS, digest, read, require, unique, write

# The native clients check each operation against a codec, an implementation
# or a formula before writing the CSVs. Check the exported evidence separately.
PANELS = {
    "p232-base": (2, "case"),
    "p232-entry": (127, "file target_ms"),
    "p232-metadata": (2, "case"),
    "p232-paused": (4, "codec cut"),
    "p232-physical": (14, "case track"),
    "p232-players": (27, "file"),
    "p232-ranges": (4, "codec cut"),
    "p232-switch": (18, "case mode cut"),
    "p234-canvases": (48, "reader api relaxed_copy cached held output"),
    "p234-pause": (168, "reader api reader_api path lane sample io_error"),
    "p234-pool": (8, "reader api one_byte_short"),
    "p234-retries": (72, "reader api fault slot pressure"),
    "p235-alpha-storage": (360, "main alpha depth request"),
    "p235-areas": (72, "x y width height depth extra side"),
    "p235-association": (192, "codec case operation id arguments"),
    "p235-attachments": (392, "codec case operation id arguments attempt"),
    "p235-blend": (8, "codec headroom reference"),
    "p235-bounded": (32, "codec reader version handles cap_kib"),
    "p235-branded": (60, "writer mode width height bits alpha sub420"),
    "p235-brands": (196, "ftyp bytes"),
    "p235-c-enums": (38, "enum"),
    "p235-camera": (48, "writer input skew_half turn output reencoder"),
    "p235-cascade-c": (144, "codec transfer edit item mode"),
    "p235-cascade": (108, "codec transfer edit output stops"),
    "p235-compact": (776, "codec case operation id arguments"),
    "p235-conflict": (275, "kind variant order step"),
    "p235-diagnostics": (12, "codec case"),
    "p235-directory": (278, "codec case operation id arguments attempt"),
    "p235-display": (8, "codec intent"),
    "p235-edges": (12, "codec case x y width height"),
    "p235-edits": (70, "codec case operation id arguments"),
    "p235-gamut": (8, "codec writer primaries"),
    "p235-go": (64, "library gomaxprocs input canceled poll"),
    "p235-gops": (48, "flip cfr writer missing reader"),
    "p235-gray": (16, "codec depth intent"),
    "p235-history": (100, "client headers codec ignore"),
    "p235-intent": (24, "codec case intent"),
    "p235-interrupt": (288, "codec library workers budget request poll repeat"),
    "p235-layers": (48, "codec grid order unified writer"),
    "p235-links": (10, "codec format"),
    "p235-lossless": (16, "codec switches plane"),
    "p235-masks": (124, "codec case operation id arguments"),
    "p235-mono": (24, "codec full writer chroma"),
    "p235-neutral": (12, "codec profile"),
    "p235-orientation": (192, "codec case operation id arguments"),
    "p235-owners": (96, "library codec workers lane shared poll"),
    "p235-parallel-alpha": (128, "codec case tiles strict chroma"),
    "p235-planes": (56, "codec alpha space chroma channel"),
    "p235-pools": (576, "library reverse requested layout stop threads"),
    "p235-positions": (8, "codec writer hint"),
    "p235-preview": (24, "config point strict limit"),
    "p235-private": (560, "format first api parameter generic input attempt"),
    "p235-profile-calls": (448, "codec case operation id arguments"),
    "p235-profiles": (28, "codec case"),
    "p235-quality": (2160, "width height pattern depth q decoder channel"),
    "p235-ranges": (180, "main alpha depth x y w h"),
    "p235-reload-rust-0": (13, "method iteration mode build"),
    "p235-reload-rust-1": (15, "method iteration mode build"),
    "p235-reload-upstream-1": (15, "method iteration mode build"),
    "p235-retain": (2, "codec"),
    "p235-rgba12": (16, "codec alpha chroma precision"),
    "p235-scale": (360, "side sampling depth flags channel"),
    "p235-sensor": (368, "grid compression view turn x y"),
    "p235-sites": (24, "codec bits h273"),
    "p235-temporal": (24, "config point frame threads"),
    "p235-threads": (42, "codec item context requested"),
    "p235-track-links": (240, "codec reverse cover step track"),
    "p235-transforms": (48, "codec case operation id arguments"),
    "p235-volume": (144, "codec case operation id arguments"),
    "p235-windows": (128, "codec case operation id arguments"),
}

PINNED = DOCS / "p23" / "linux.csv"


def normalize(name, record):
    row = record.copy()
    if name == "p234-pool":
        before, after = (int(row.pop(k)) for k in ("before_hwm_kib", "after_hwm_kib"))
        require(0 < before <= after, f"invalid RSS measurements: {record}")
    if name == "p235-parallel-alpha" and row["case"] == "grid" and row["tiles"] in ("ps", "sp"):
        # Parallel 1.23.7 can inherit premultiplication from the last tile to
        # finish. Only its flag may vary, never serial, Rust or either plane.
        require(row.pop("upstream_flags") in ("0", "1", "0,1"), "bad upstream premultiplication")
    if name == "p235-pools":
        baseline, peak, final = (
            int(row[k]) for k in ("baseline_tasks", "observed_tasks", "final_tasks")
        )
        require(baseline == final > 0 and peak >= baseline + (row["threads"] == "3"), "worker teardown")
        del row["observed_tasks"]
        # The C library compares pointers in a set. Check that selected API
        # against its *own* enumeration and preserve the real codec order.
        if row["library"] == "upstream":
            first = row.pop("first")
            require(first in ("5", "6"), "unregistered decoder")
            api = first if row["requested"] == "0" else row["requested"]
            calls = row["factories"]
            require(calls[::2] == api * int(row["opened"]), "wrong decoder factory")
            require(row.pop("limits") == (row["opened"] if api == "6" else "0"), "bad v6 budget count")
            row["factories"] = calls[1::2]
    if name == "p235-camera":
        # Trigonometry and matrix reduction differ below the Q30 error.
        require(0 <= float(row.pop("retained_max_px")) < 1e-10, "camera projection changed")
        if row["axes"] == "q30":
            error = float(row["axes_max_px"])
            require(0 <= error < 1e-5, "Q30 projection changed")
            row["axes_max_px"] = f"{error:.6e}"
    if name == "p235-display":
        # LCMS float source error is measured in fractions of a 16-bit code.
        # Continue to pin both integer errors and the number of samples.
        error = float(row.pop("source_max16"))
        require(0 <= error < 0.04, "device-profile source error")
    return row


def canonical(name, rows):
    count, fields = PANELS[name]
    unique(rows, count, fields)
    return {tuple(row[k] for k in fields.split()): normalize(name, row) for row in rows}


def fingerprint(table):
    data = [table[key] for key in sorted(table)]
    return sha256(json.dumps(data, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def revised_pin(name, pin):
    """Derive only the approved P24 write-back changes from the frozen P23 rows."""
    changes = {
        "p235-directory": ("property", "added.bin", "0/0,4/0,0,4/0", "0/0,0/0,5,0/0", 8),
        "p235-edits": ("brand", "branded.bin", "0/0,4/0", "0/0,0/0", 6),
    }
    if name not in changes:
        return pin
    op, arg, previous, updated, expected = changes[name]
    table = canonical(name, read(PINNED.parent / f"{name}.csv"))
    require(fingerprint(table) == pin["normalized_sha256"], f"{name}: invalid archive")
    count = 0
    for row in table.values():
        if row["operation"] == op and row["arguments"] == arg:
            require(row["rust"] == row["upstream"] == previous, f"{name}: incorrect baseline")
            row.update(rust=updated, same="0")
            count += 1
    require(count == expected, f"{name}: wrong number of write-back probes")
    return dict(pin, normalized_sha256=fingerprint(table))


def reconcile(root, output, pinned=PINNED, p24=False):
    reference = read(pinned)
    unique(reference, len(PANELS), "panel")
    by_name = {row["panel"]: row for row in reference}
    report = []
    for arch in ARCHES:
        panels = {p.stem for p in (root / f"reports-{arch}/p23").glob("*.csv")}
        require(panels == PANELS.keys(), f"{arch}: unexpected panel set {panels ^ PANELS.keys()}")
    for name, (count, _) in PANELS.items():
        files = [root / f"reports-{arch}/p23/{name}.csv" for arch in ARCHES]
        a, b = (canonical(name, read(file)) for file in files)
        if a != b:
            key = next(k for k in sorted(a.keys() | b.keys()) if a.get(k) != b.get(k))
            raise ValueError(f"{name}: cross-platform difference for {key}")
        signature = dict(panel=name, rows_per_host=str(count), normalized_sha256=fingerprint(a))
        pin = by_name.get(name)
        if p24:
            pin = revised_pin(name, pin)
        require(signature == pin, f"{name}: changed normalized observations")
        report.append(
            dict(
                **signature,
                **{f"{arch}_sha256": digest(p) for arch, p in zip(ARCHES, files, strict=True)},
            )
        )
    output.mkdir(parents=True, exist_ok=True)
    write(output, "p23-pair", report)
    print(
        len(report),
        "P23 panels compared,",
        sum(int(r["rows_per_host"]) for r in report),
        "rows per host",
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--p24", action="store_true", help="compare against the imported writer contract")
    args = parser.parse_args()
    reconcile(args.root, args.output, p24=args.p24)
