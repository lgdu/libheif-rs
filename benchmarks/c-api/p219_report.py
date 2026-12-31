#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate both P13 native report artifacts, including P21.5–8 and the 169 older panels."""

import argparse
from collections import Counter
import csv
import io
from hashlib import sha256
from itertools import product
import math
from pathlib import Path
import re

from p21_report import ARCHES, DOCS, read


# Keep timestamps and process high-water marks in the download, but check
# identities, CPU count, output geometry and SHA-256 against the old run.
VOLATILE = {"original_median_ns", "original_peak_kib", "rust_median_ns", "rust_peak_kib"}
NEW = {
    "colour": (32, "codec writer edit item handle"),
    "renditions": (4, "codec variant"),
    "direct": (465, "symbol"),
    "players": (12, "codec gap_ms audio fill"),
    "delayed": (12, "codec writer mode"),
    "runs": (2, "codec"),
    "bindings": (21, "client codec case"),
    "legacy": (26, "decoder case flag"),
    "commands": (28, "client codec case"),
    "plugin_cycles": (2, "discovery"),
    "devices": (112, "profile intent operation"),
    "chart": (2, "provider"),
    "icc_read": (28, "profile codec writer"),
    "apertures": (9, "scale codec stops"),
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def write(out, name, rows):
    rows = list(rows)
    with (out / (name + ".csv")).open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def digest(file):
    return sha256(file.read_bytes()).hexdigest()


def unique(rows, count, keys):
    require(
        len(rows) == count == len({tuple(r[k] for k in keys.split()) for r in rows}),
        f"expected {count} distinct {keys} observations",
    )


def stable_rgb(rows, panel):
    previous = read(DOCS / "p21/rgb8.csv")
    expected = [r for r in previous if panel == "linux-summary" or panel == "reports-" + r["arch"]]
    require(len(rows) == len(expected) != 0, "incomplete RGB replay")
    for row, old in zip(rows, expected, strict=True):
        require(
            row.keys() == old.keys() and all(row[k] == old[k] for k in old.keys() - VOLATILE),
            "RGB inputs or decoded pixels changed",
        )
        require(
            all(math.isfinite(float(row[k])) and float(row[k]) > 0 for k in VOLATILE),
            "missing RGB measurements",
        )


def sequence_replay(path, rows, old_sha, changes=None):
    """Invert the reviewed P24 encoder digests, then verify *all* P21 bytes.

    C and C++ compare both readers on the same files in p135.py. Only a
    Rust writer can change the compressed bytes or the resulting pixels.
    Timelines, original-writer results, callback order, errors and test
    identities remain covered by the original SHA-256.
    """
    if changes is None:
        changes = read(DOCS / "p24/sequence-changes.csv")
    unique(changes, 182, "panel index")
    require(Counter(c["panel"] for c in changes) ==
            {"p135-observations.csv": 114, "p141b-plugin.csv": 68}, "changed P24 encoder scope")
    require(rows and path.name in ("p135-observations.csv", "p141b-plugin.csv"), "unknown encoder panel")
    restored = [row.copy() for row in rows]
    for change in changes:
        if change["panel"] != path.name:
            continue
        no = int(change["index"])
        require(0 <= no < len(rows), "bad encoder observation index")
        row = restored[no]
        before, now = (change[k] for k in ("previous", "current"))
        pattern = "[0-9a-f]{8}" if "case" in row else "[0-9a-f]{8}/[0-9a-f]{8}"
        require(before != now and all(re.fullmatch(pattern, x) for x in (before, now)),
                "invalid P24 digest change")
        if "case" in row:
            key = row["case"] + "/" + row["line"]
            data = row["value"].split(" ")
            require(len(data) >= 3 and "-rust-" in key and data[0].startswith("frame-1-") and data[2] == now,
                    f"unexpected frame digest at {key}")
            data[2] = before
            row["value"] = " ".join(data)
        else:
            key = "/".join(row[k] for k in ("writer", "format", "layout", "mode"))
            # The original raw skip leaves its cursor on the old sample.
            # Keep the two observed packet streams separate in that case.
            a, b = row["original_packet_hash"], row["rust_packet_hash"]
            require(row["writer"] == "rust" and f"{a}/{b}" == now and (a == b or row["mode"] == "skip"),
                    f"unexpected plugin packets at {key}")
            row["original_packet_hash"], row["rust_packet_hash"] = before.split("/")
        require(key == change["key"], f"wrong encoder case {key}")
    buf = io.StringIO(newline="")
    writer = csv.DictWriter(buf, fieldnames=list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(restored)
    require(sha256(buf.getvalue().encode()).hexdigest() == old_sha, f"unreviewed change in {path}")


def legacy(root, summary):
    expected = read(DOCS / "p21/regression.csv")
    unique(expected, 169, "panel file")
    for entry in expected:
        panel, file = entry["panel"], entry["file"]
        path = (summary if panel == "linux-summary" else root / panel) / file
        rows = read(path)
        require(len(rows) == int(entry["rows"]), f"panel size changed in {path}")
        sha = digest(path)
        kind = "identical"
        if file in {"p13-rgb8.csv", "c-rgb8.csv"}:
            stable_rgb(rows, panel)
            kind = "same-pixels"
        elif file in {"p135-observations.csv", "p141b-plugin.csv"}:
            sequence_replay(path, rows, entry["sha256"])
            kind = "encoder-profile"
        elif panel == "linux-summary" and file == "p13-native.csv":
            # Keep previous snapshots as controls. Only the named C
            # tests can change. Also check the complete live roster per CPU.
            expected = (DOCS / "p23/p13-native.csv").read_bytes()
            names = [r["test"] for r in read(DOCS / "p23/capi-tests.csv")]
            before = [r["test"] for r in read(DOCS / "p22/capi-tests.csv")]
            additions = {
                "limits::tests::a_derived_table_may_only_reduce_the_context_limits",
                "metadata::upstream::only_wrapped_1237_xmp_can_retry_the_raw_deflate_label",
            }
            require(len(before) == len(set(before)) == 129 and not set(before) & additions
                    and names == sorted([*before, *additions]), "incomplete C test roster")
            previous = expected.replace(f",{len(names)},".encode(), b",129,")
            require(previous == (DOCS / "p22/p13-native.csv").read_bytes(), "P22 controls changed")
            prior = previous.replace(b",129,", b",128,")
            require(sha256(prior).hexdigest() == entry["sha256"], "native controls changed")
            additions = {
                "encoder::settings::storage_controls_do_not_create_codec_parameters",
                "plugins::decoder::packet::tests::jpeg_still_checks_negotiated_layout_at_the_marker_boundary",
                "sequence::uncv::tests::rejected_sample_does_not_advance_the_track_or_retain_scratch",
            }
            require(not set(names) & additions, "duplicate P24 test")
            current = expected.replace(f",{len(names)},".encode(), f",{len(names)+len(additions)},".encode())
            require(path.read_bytes() == current, "unexpected native test summary")
            names = sorted([*names, *additions])
            for arch in ARCHES:
                log = (root / f"reports-{arch}/capi.txt").read_text()
                passed = re.findall(r"^test (.+) \.\.\. ok$", log, re.M)
                require(sorted(passed) == names, f"unexpected C tests on {arch}")
            kind = "test-added"
        else:
            require(sha == entry["sha256"], f"review changed reference before accepting {path}")
        yield dict(panel=panel, file=file, rows=len(rows), sha256=sha, comparison=kind)


def public(folder, arch):
    rust = read(folder / "abi/c-abi-rust.csv")
    upstream = read(folder / "abi/c-abi-symbols.csv")
    require(rust == read(DOCS / "c-abi-rust.csv"), "Rust symbol or signature changed")
    unique(rust, 466, "name")
    require(Counter(r["elf_type"] for r in rust) == {"FUNC": 465, "OBJECT": 1}, "ABI object kind")
    for a, b in zip(rust, upstream, strict=True):
        b["reference_signature"] = b.pop("signature")
        require(a == b, "upstream and Rust ABI inventories disagree")
    files = read(folder / "c-read.csv")
    unique(files, 357, "set source path")
    frames = read(folder / "c-sequences-public.csv")
    unique(frames, 119, "codec file frame")
    for codec, exact, extra, count in [("HEIC", 103, 0, 24), ("AVIF", 247, 1, 95)]:
        items = [r for r in files if r["set"] == codec]
        seen = Counter(r["result"] for r in items)
        require(
            seen == Counter({"exact": exact, "both-rejected": 3, "only-rust": extra}),
            f"unexpected {arch} {codec} public result {seen}",
        )
        stream = [r for r in frames if r["codec"] == codec]
        require(
            len(stream) == count
            and all(
                int(r["frame"]) == i
                and int(r["duration"]) > 0
                and r["comparison"] == "exact"
                and re.fullmatch("[a-f0-9]{64}", r["yuv_sha256"])
                for i, r in enumerate(stream)
            ),
            "timing, order or frame mismatch",
        )
        yield dict(
            arch=arch,
            codec=codec,
            files=len(items),
            exact=exact,
            both_rejected=3,
            only_rust=extra,
            only_original=0,
            frames=count,
            functions=465,
            objects=1,
        )


def validate(name, rows):
    unique(rows, *NEW[name])
    if name == "colour":
        keys = NEW[name][1].split()
        expected = product(("avif", "heic"), ("libheif", "rust"), "01", "12", ("9/13/1/1", "9/13/9/1"))
        require({tuple(r[k] for k in keys) for r in rows} == set(expected), "missing colour control")
        packets = {}
        rgb = {}
        for r in rows:
            # Changing a container matrix must leave coded bytes alone while
            # actually changing RGB. A second item's amve/ndwt must not.
            payload = (r["codec"], r["writer"], r["edit"])
            require(
                re.fullmatch("[a-f0-9]{64}", r["mdat"])
                and packets.setdefault(payload, r["mdat"]) == r["mdat"],
                "coding changed",
            )
            key = (r["codec"], r["item"], r["handle"])
            require(
                re.fullmatch("[a-f0-9]{16}", r["rgb_fnv64"])
                and rgb.setdefault(key, r["rgb_fnv64"]) == r["rgb_fnv64"],
                "unexpected RGB change",
            )
            i = int(r["item"]) - 1
            require(
                r["decoded"] == "1/13/6/1"
                and r["clli"] == f"{1000 + i}/{400 + i}"
                and r["mastering"] == f"{15635 + i}/{16450 + i}/{10000000 + i}/{50 + i}",
                "wrong decoded color labels or light metadata",
            )
            second = r["edit"] == "1" and r["item"] == "2"
            require(
                r["white"] == ("2030001" if second else "0")
                and r["ambient"] == ("45001/15635/16450" if second else "0/0/0"),
                "wrong display owner",
            )
        for codec, item in product(("avif", "heic"), "12"):
            require(rgb[codec, item, "9/13/1/1"] != rgb[codec, item, "9/13/9/1"], "matrix ignored")
    if name == "renditions":
        require(
            {(r["codec"], r["variant"]) for r in rows}
            == set(product(("heic", "avif"), ("missing", "distinct"))),
            "missing rendition control",
        )
        for r in rows:
            require(
                r["primary"] != r["alternate"]
                and r["base_mdcv_peak"] == "10000000"
                and r["alternate_mdcv_peak"] == ("absent" if r["variant"] == "missing" else "10000001")
                and r["alternate_primaries"] == "12"
                and r["base_clli"] == "1065/311"
                and r["alternate_clli"] == ("absent" if r["variant"] == "missing" else "1066/312"),
                "different rendition metadata",
            )
    if name == "direct":
        expected = {r["name"] for r in read(DOCS / "c-abi-rust.csv") if r["elf_type"] == "FUNC"}
        require({r["symbol"] for r in rows} == expected, "incorrect call inventory")
        for r in rows:
            common = (set(r["upstream"].split()) | set(r["upstream_optional"].split())) & set(
                r["rust"].split()
            )
            require(common, "missing shared client for " + r["symbol"])
    if name == "players":
        for r in rows:
            gap = (int(r["gap_ms"]), int(r["fill"]))
            n = 10 if gap[1] else 8
            require(
                gap in {(0, 0), (20, 0), (20, 1)}
                and r["codec"] in {"av1", "hevc"}
                and r["audio"] in {"0", "1"}
                and int(r["frames"]) == n
                and int(r["duration_ms"]) == 310 + 2 * gap[0]
                and r["c_planes"] == "exact"
                and r["rust_fragment"] == "exact"
                and r["original_fragment"] == "2/0"
                and r["gst_pts_pixels"] in ("", str(n)),
                "invalid player timeline",
            )
            require(
                (r["ffmpeg"] == "exact" and int(r["ffmpeg_frames"]) == n)
                or (gap == (20, 0) and r["ffmpeg"] == "edit-list"),
                "unexpected FFmpeg output",
            )
    if name == "runs":
        for r in rows:
            require(
                [int(r[k]) for k in ("moofs", "packets", "dts_intervals")] == [2, 34, 30]
                and sum(
                    int(r[k]) for k in ("explicit_duration", "missing_duration", "differing_duration")
                )
                == 34,
                "fragment coverage",
            )
    if name == "delayed":
        paired = {}
        for r in rows:
            key = (r["codec"], r["mode"])
            data = {k: v for k, v in r.items() if k not in {"writer", "color_drains", "alpha_drains"}}
            require(
                r["writer"] in ("rust", "original")
                and r["frames"] == "8"
                and r["alpha_packets"] == r["color_packets"] == "4"
                and paired.setdefault(key, data) == data,
                "post-drain packets, order or pixels differ",
            )
        require(len(paired) == 6, "missing delayed producer")
    if name == "bindings":
        require(Counter(r["client"] for r in rows) == {"go": 3, "node": 4, "cpp": 14}, "missing binding")
        for r in rows:
            if r["client"] == "node" and r["case"] == "early":
                require(
                    r["rust"] == "ok+ok"
                    and len(r["reference"].split("+")) == 2
                    and set(r["reference"].split("+")) <= {"ok", "6/1000"},
                    "unexpected release outcome",
                )
            else:
                require(r["reference"] == r["rust"], "binding result")
            if r["case"] == "rebind":
                expected = next(t for t in rows if t["codec"] == r["codec"] and t["case"] == "ok")
                require(r["rust_pixels"] == expected["rust_pixels"], "changed retained handle")
            elif r["client"] != "node" or r["case"] != "early":
                require(r["reference_pixels"] == r["rust_pixels"], "binding pixels")
    if name == "legacy":
        require(Counter(r["decoder"] for r in rows) == {"libde265": 13, "dav1d": 13}, "old clients")
        for r in rows:
            if r["case"].startswith("tile"):
                require(r["flag"] == "5" and r["result"] == "0", "bad tile")
            elif r["case"] == "absent":
                require(r["value"] == "1", "missing decoder fallback")
    if name == "commands":
        require(all(r["reference"] == r["rust"] for r in rows), "command status drift")
    if name == "plugin_cycles":
        require(
            {r["discovery"] for r in rows} == {"0", "1"}
            and all(
                [r[k] for k in "rounds workers init cleanup sessions".split()]
                == ["16", "8", "32", "32", "64"]
                for r in rows
            ),
            "plugin lifecycle",
        )
    if name == "devices":
        for r in rows:
            missing = r["type"] == "lut" and r["intent"] == "2"
            if missing:
                require(r["result"] == "missing-table" and r["pixels"] == "0", "LUT intent substitution")
            else:
                require(
                    r["result"] == "checked"
                    and r["pixels"] == "2919"
                    and 0 <= float(r["mean_codes"]) <= int(r["max_codes"]) <= 8,
                    "ICC drift",
                )
        require(sum(r["result"] == "checked" for r in rows) == 100, "missing display results")
    if name == "chart":
        require(
            all(
                r["patches"] == "175"
                and 0 <= float(r["mean_dE76"]) < 0.08
                and 0 <= float(r["max_dE76"]) < 1.5
                for r in rows
            ),
            "chart fit",
        )
    if name == "icc_read":
        expected = set(product([f"D{i}" for i in range(1, 8)], ("avif", "heic"), ("libheif", "rust")))
        require(
            {(r["profile"], r["codec"], r["writer"]) for r in rows} == expected
            and all(r["handle"] == r["decoded"] == "exact" for r in rows),
            "ICC cross-read drift",
        )
    if name == "apertures":
        outputs = {"0": "sRGB", "1": "Display P3", "2": "BT.2020"}
        combinations = {("uniform", "heic"), ("uniform", "avif"), ("nonuniform", "avif")}
        require(
            all(
                (r["scale"], r["codec"]) in combinations
                and outputs.get(r["stops"]) == r["output"]
                and r["base"] == "114x120"
                and r["gain"] == ("76x80" if r["scale"] == "uniform" else "75x79")
                and re.fullmatch("[a-f0-9]{64}", r["rgba16_sha256"])
                for r in rows
            ),
            "aperture results",
        )


def cross_arch(name, a, b):
    # The encoder bitstream is not required to match across CPU families.
    # The same-file edit and both reader comparisons have already checked
    # the payload, all raw metadata and decoded pixel hashes on each host.
    # Deployment versions can affect the last bit of numerical ICC results.
    # Never discard a pixel digest or status when normalizing host columns.
    numeric = {
        "colour": {"mdat"},
        "renditions": {"mdat"},
        "devices": {"lcms", "mean_codes", "max_codes"},
        "chart": {"mean_dE76", "median_dE76", "p95_dE76", "max_dE76"},
    }
    for first, second in zip(a, b, strict=True):
        require(first.keys() == second.keys(), f"different {name} columns")
        delta = {k for k in first if first[k] != second[k]}
        require(delta <= numeric.get(name, set()), f"platform difference {name}: {sorted(delta)}")


def collect(root, output, summary=None):
    summary = summary or root / "linux-summary"
    records = list(legacy(root, summary))
    panels = {}
    results = []
    for arch in ARCHES:
        folder = root / f"reports-{arch}"
        results.extend(public(folder, arch))
        for name in NEW:
            path = folder / f"p219/{name}.csv"
            rows = read(path)
            validate(name, rows)
            panels[arch, name] = rows
            records.append(
                dict(
                    panel=folder.name,
                    file=f"p219/{name}.csv",
                    rows=len(rows),
                    sha256=digest(path),
                    comparison="new",
                )
            )
    for name in NEW:
        cross_arch(name, *(panels[arch, name] for arch in ARCHES))
    output.mkdir(parents=True, exist_ok=True)
    write(output, "regression", records)
    write(output, "public", results)
    for name in NEW:
        write(output, name, (dict(arch=arch, **r) for arch in ARCHES for r in panels[arch, name]))
    write(output, "rgb8", read(summary / "p13-rgb8.csv"))
    print(len(records), "panels,", sum(r["rows"] for r in records), "observations")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path, help="Parent of linux-summary and both reports-ARCH directories")
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--summary", type=Path, help="Override the P13 summary directory")
    args = p.parse_args()
    collect(args.root, args.output, args.summary)
