# SPDX-License-Identifier: LGPL-3.0-or-later
"""Acceptance math: no tolerance from rounding, no borrowing across architectures."""
import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from p13_report import AVIF, INPUTS, SINGLE, SDK_SHA256, SDK_VERSION, reduce_reports


def synthetic(arch):
    links = {name: {"decoder": "b" * 64} for name in ("same_codec", "upstream")}
    links["rust"] = {"decoder": SDK_SHA256[arch]}
    report = dict(arch=arch, commit="c"*40, cpus=[0, 1], runs=12, warmups=2, sdk=SDK_VERSION,
                  dav1d="d"*64, links=links, rows=[])
    for label in sorted(INPUTS):
        for n in ([1] if label in SINGLE else [1, 2]):
            trials = dict(upstream=[[200, 100]]*12, rust=[[100, 60]]*11 + [[100, 70]])
            if label not in AVIF:
                trials["same_codec"] = [[201, 101]]*12
            report["rows"].append(dict(label=label, cpus=n, width=41, height=52, bits=8,
                                       rgb_sha256="0"*64, trials_ns_kib=trials))
    return report


class P13Report(unittest.TestCase):
    def test_targets_and_whole_process_peak(self):
        reports = [synthetic(a) for a in sorted(SDK_SHA256)]
        reports[0]["rows"][0]["trials_ns_kib"]["rust"][-1] = [101, 71]
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            reduce_reports(reports, root)
            with (root / "p13-decode.csv").open() as f:
                rows = list(csv.DictReader(f))
            scored = [r for r in rows if r["codec"] != "HEIC-control"]
            self.assertEqual(len(scored), 52)
            self.assertEqual(sum(int(r["both_ok"]) for r in scored), 51)
            self.assertEqual(sum(int(r["time_ok"]) for r in scored), 52)
            with (root / "p13-trials.csv").open() as f:
                self.assertEqual(len(list(csv.DictReader(f))), (18*3+8*2)*12*2)

    def test_bad_inputs(self):
        for change in ("duplicate", "commit", "pixel", "missing", "sdk"):
            reports = [synthetic(a) for a in sorted(SDK_SHA256)]
            r = reports[0]
            if change == "duplicate":
                r["rows"][-1] = r["rows"][0]
            elif change == "commit":
                r["commit"] = "d"*40
            elif change == "pixel":
                r["rows"][0]["rgb_sha256"] = "1"*64
            elif change == "missing":
                r["rows"][0]["trials_ns_kib"]["rust"].pop()
            else:
                r["sdk"] = "development"
            with self.subTest(change=change), TemporaryDirectory() as tmp, self.assertRaises(ValueError):
                reduce_reports(reports, Path(tmp))


class PublishedMeasurements(unittest.TestCase):
    """Recompute all published panels from the anonymous tables, offline."""

    @staticmethod
    def read(path):
        with path.open(encoding="utf-8") as f:
            return list(csv.DictReader(f))

    def test_recompute_published_scores(self):
        from collections import defaultdict
        from p13_report import LABELS

        docs = Path(__file__).resolve().parents[2] / "docs"
        metadata = self.read(docs / "p13-benchmark-builds.csv")
        self.assertEqual(len(metadata), 4)
        labels = {v: k for k, v in LABELS.items()}
        originals = {}
        from p14_report import sensitivity, stages
        latest = self.read(docs / "p140/builds.csv")
        self.assertEqual(len(latest), 2)
        for directory, revision, prefix in [(docs / "p13-first", "6bd87cd", "p13-"),
                                            (docs, "7cdefee", "p13-"), (docs / "p140", "d272ebf", "")]:
            reports = {}
            for build in (metadata if prefix else latest):
                if not build["commit"].startswith(revision):
                    continue
                links = {key: {"decoder": build[field]} for key, field in (
                    ("upstream", "upstream_de265"), ("same_codec", "upstream_de265"), ("rust", "rust_de265"))}
                reports[build["arch"]] = dict(arch=build["arch"], commit=build["commit"], runs=12,
                                              warmups=2, cpus=[0, 1], sdk=build["sdk"], links=links,
                                              dav1d=build["dav1d"], rows=[])
                if not prefix:
                    links["upstream"].update(container=build["upstream_heif"], worker=build["reference_worker"])
                    links["rust"]["worker"] = build["heic_rust_worker"]
                    reports[build["arch"]].update(
                        date=build["date"], avif_worker=build["avif_worker"],
                        profile_workers={v: build[v+"_profile"] for v in ("p13", "current")},
                        stages=defaultdict(lambda: defaultdict(list)))
            trials = defaultdict(lambda: defaultdict(list))

            def key(row):
                return tuple(row[k] for k in ("arch", "codec", "sample", "cpus"))

            for record in self.read(directory / f"{prefix}trials.csv"):
                group = trials[key(record)][record["worker"]]
                self.assertEqual(int(record["trial"]), len(group) + 1)
                group.append((int(record["ns"]), int(record["kib"])))
            for record in self.read(directory / f"{prefix}decode.csv"):
                if record["codec"] == "HEIC-control":
                    continue
                name = record["sample"]
                signature = record["rgb_sha256"]
                self.assertEqual(originals.setdefault(name, signature), signature)
                reports[record["arch"]]["rows"].append(dict(
                    label=labels.get(name, name), rgb_sha256=signature, trials_ns_kib=trials.pop(key(record)),
                    **{k: int(record[k]) for k in ("cpus", "width", "height", "bits")}))
            self.assertFalse(trials)
            with TemporaryDirectory() as tmp:
                reduce_reports(list(reports.values()), Path(tmp), prefix)
                filenames = [f"{prefix}{stem}.csv" for stem in ("decode", "decode-summary", "trials")]
                if not prefix:
                    for r in self.read(directory / "stages-raw.csv"):
                        group = reports[r["arch"]]["stages"][r["sample"]][r["version"]]
                        self.assertEqual(int(r["trial"]), len(group)+1)
                        group.append([int(r[k+"_ns"]) for k in ("wall", "cpu", "dav1d", "pixels")])
                    stages(list(reports.values()), Path(tmp))
                    sensitivity(list(reports.values()), Path(tmp))
                    filenames.extend(["builds.csv", "stages.csv", "stages-raw.csv", "sensitivity.csv"])
                for filename in filenames:
                    self.assertEqual((Path(tmp) / filename).read_bytes(), (directory / filename).read_bytes())
