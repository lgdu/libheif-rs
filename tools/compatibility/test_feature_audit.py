# SPDX-License-Identifier: LGPL-3.0-or-later
"""Test the acceptance contract and projections, without fixing today's completion rate."""

from collections import Counter
import csv
from dataclasses import astuple, replace
from hashlib import sha256
from io import StringIO
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from catalog import COLUMNS, DEST, ROOT, VERSION, source_files
import feature_audit as audit
from feature_report import audit_report, ratio
from matrix import HERE, append_history, apply_status, assemble, outputs
from review import historical_features, p21_audit, p22_audit, p23_audit


def read(path):
    with path.open(newline="", encoding="utf-8") as f:
        return list(csv.DictReader(f))


def write(path, fields, rows):
    with path.open("w", newline="", encoding="utf-8") as f:
        writer = csv.DictWriter(f, fieldnames=fields, delimiter="\t", quoting=csv.QUOTE_NONE)
        writer.writeheader()
        for row in rows:
            writer.writerow({k: v or "-" for k, v in row.items()})
    return path


class FeatureReview(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = source_files(ROOT / f"target/libheif-bench/libheif-{VERSION}.tar.gz")
        cls.tables = assemble(cls.data)
        apply_status(cls.tables, HERE / "status.tsv", latest=False)
        append_history(cls.tables)
        cls.previous = cls.tables["features"]
        cls.active = list(cls.previous)
        cls.records = audit.apply(cls.active)
        cls.rules = list(audit.read_table(audit.CRITERIA, audit.KEYS).values())
        cls.observations = list(audit.read_table(audit.FINDINGS, audit.RESULTS).values())

    def test_historical_snapshot_is_reproducible(self):
        # The complete feature export at 7ba07b5, before applying any current decisions.
        prior = StringIO()
        writer = csv.writer(prior, lineterminator="\n")
        writer.writerow(COLUMNS)
        writer.writerows(astuple(r) for r in self.previous)
        self.assertEqual(sha256(prior.getvalue().encode()).hexdigest(),
                         "512fce54b46b32f57c33047b9281b3b4ab804370f3cda4bbc1e3e878b38a77f2")
        cohort = [(r.group, r.name) for r in self.previous if r.implementation == "部分实现"]
        self.assertEqual(historical_features(), cohort)
        self.assertEqual(len(set(cohort)), 96)
        rows = {(r.group, r.name): r for r in self.previous}
        for archive in (p21_audit(), p22_audit(), p23_audit()):
            self.assertCountEqual([(r["模块"], r["条目"]) for r in archive], cohort)
            for record in archive:
                row = rows[record["模块"], record["条目"]]
                batch = record.get("批次", "")
                if batch.startswith(("P22.", "P23.")) or not batch and record["复核方式"] in ("新增对照", "Rust 专测"):
                    self.assertIn(record["本次核验范围"], row.gap)
                if batch.startswith("P23."):
                    self.assertIn(record["剩余限制"], row.gap)
        for old, entry in zip(self.previous, self.records, strict=True):
            self.assertEqual((old.implementation, old.verification), (entry["P23 实现"], entry["P23 验证"]))

    def test_identity_and_verdicts_survive_reordering(self):
        self.assertCountEqual([r["编号"] for r in self.rules], [f"F{i:03}" for i in range(1, 146)])
        with TemporaryDirectory() as temp:
            criteria = write(Path(temp) / "criteria.tsv", audit.KEYS, reversed(self.rules))
            results = write(Path(temp) / "findings.tsv", audit.RESULTS, reversed(self.observations))
            self.assertEqual(audit.records(self.previous, results, criteria), self.records)
        self.assertEqual(audit.records(self.previous[::-1]), self.records[::-1])

    def test_published_views_share_one_assessment(self):
        self.assertEqual(audit.current(self.active), self.records)
        csv_rows = read(DEST.parent / "feature-audit.csv")
        self.assertEqual(csv_rows, self.records)
        self.assertEqual(tuple(csv_rows[0]), audit.CSV_FIELDS)
        self.assertEqual(audit_report(self.records), (DEST.parent / "feature-audit.zh-CN.md").read_text())
        table = read(DEST / "features.csv")
        self.assertEqual([list(r.values()) for r in table], [list(astuple(r)) for r in self.active])
        for row, result in zip(self.active, self.records, strict=True):
            self.assertIn(result["核对结果"], row.gap)
            for reason in audit.REASONS:
                self.assertEqual(reason + "　" in row.gap, bool(result[reason]))
            for field in ("实现依据", "验证依据"):
                self.assertLessEqual(set(result[field].split()), set(row.evidence.split()))
        c = audit.totals(self.records)
        for field in ("实现状态", "验证状态"):
            for status, count in Counter(r[field] for r in csv_rows).items():
                self.assertEqual(c[status], count)
        for reason in audit.REASONS:
            self.assertEqual(c[reason], sum(bool(r[reason]) for r in csv_rows))

    def test_every_published_id_and_pending_link_resolves(self):
        all_ids = [r["编号"] for r in self.records]
        body = (DEST.parent / "compatibility.zh-CN.md").read_text()
        anchors = re.findall(r'<a id="(f[0-9]{3})"></a>', body)
        self.assertCountEqual(anchors, [code.lower() for code in all_ids])
        report = audit_report(self.records)
        pending = report.split("## 尚未通过全部验证的", 1)[1].split("## 判定和复现", 1)[0]
        ids = re.findall(r"compatibility\.zh-CN\.md#(f[0-9]{3})\)", pending)
        self.assertCountEqual(ids, [r["编号"].lower() for r in self.records if r["验证状态"] != "已验证"])
        self.assertLessEqual(set(re.findall(r"compatibility\.zh-CN\.md#(f[0-9]{3})\)", report)), set(anchors))

    def test_transition_links_count_an_id_only_once(self):
        rows = [dict(r) for r in self.records]
        first = rows[0]
        first.update({"P24.0 实现": "已实现", "P24.0 验证": "已验证",
                      "实现状态": "部分实现", "验证状态": "局部验证"})
        before_after = ("实现", "验证")
        changed, back = [], []
        for row in rows:
            if any(row["P24.0 " + k] != row[k + "状态"] for k in before_after):
                changed.append(row["编号"].lower())
            if any(row["P24.0 " + k] == "已" + k != row[k + "状态"] for k in before_after):
                back.append(row)
        report = audit_report(rows).split("## 这次改了什么", 1)[1].split("## 按模块复算", 1)[0]
        self.assertIn(f"回退 {len(back)} 项", report)
        self.assertCountEqual(re.findall(r"compatibility\.zh-CN\.md#(f[0-9]{3})\)", report), changed)

    def test_projection_is_idempotent_and_rejects_stale_evidence(self):
        again = list(self.active)
        audit.apply(again)
        self.assertEqual(again, self.active)
        # A future unimplemented row may legitimately have no active proof paths.
        # Exercise the stale projection check against an explicit proof, not today's F001.
        sample = {**self.records[0], "验证依据": "crates/heif-core/tests/file_type.rs"}
        row = audit.project(self.previous[0], sample)
        with patch.object(audit, "records", return_value=[sample]):
            self.assertEqual(audit.current([row]), [sample])
            for field in ("gap", "evidence"):
                with self.subTest(field=field), self.assertRaisesRegex(ValueError, "Stale"):
                    audit.current([replace(row, **{field: "stale"})])

    def test_new_outcomes_do_not_move_the_historical_cohort(self):
        # Synthetic extremes exercise promotion, regression and hardware annotations.
        # No change to the records on disk or to any archived review is necessary.
        with TemporaryDirectory() as temp:
            test_file = Path(temp) / "test.tsv"
            edited = [{**row, **dict.fromkeys(audit.REASONS, ""), "实现状态": "已实现",
                       "验证状态": "已验证", "实现依据": "crates/heif-core/src/file_type.rs",
                       "验证依据": "crates/heif-core/tests/file_type.rs", "核对结果": "模拟通过"}
                      for row in self.observations]
            edited[0]["真机待验证"] = "模拟真机补验"
            write(test_file, audit.RESULTS, edited)
            tables = assemble(self.data)
            # Even an early projection must not break replay of P21 through P23.
            audit.apply(tables["features"], test_file)
            with patch.object(audit, "FINDINGS", test_file):
                apply_status(tables, HERE / "status.tsv")
                published = outputs(tables)
                rows = list(csv.DictReader(StringIO(published[DEST.parent / "feature-audit.csv"])))
                total = len(self.rules)
                self.assertEqual(audit.totals(rows)["已验证"], total)
                self.assertEqual(audit.totals(rows)["真机待验证"], 1)
                self.assertIn(ratio(total, total), published[DEST.parent / "compatibility.zh-CN.md"])
                self.assertEqual(sum(r["P23 实现"] == "部分实现" for r in rows), len(historical_features()))
                for item in edited:
                    item.update({"实现状态": "部分实现", "验证状态": "局部验证", "Rust 功能缺失": "模拟缺口"})
                write(test_file, audit.RESULTS, edited)
                with self.assertRaisesRegex(ValueError, "Stale"):
                    outputs(tables)
                active = list(self.previous)
                changed = audit.apply(active)
                self.assertEqual(audit.totals(changed)["已验证"], 0)
                self.assertEqual(audit.totals(changed)["部分实现"], total)
                self.assertEqual(audit.totals(changed)["原已验证"], audit.totals(self.records)["原已验证"])
                self.assertIn(ratio(0, total), audit_report(changed))

    def test_contract_cannot_be_silently_relaxed_or_misassigned(self):
        first, *others = self.rules
        with TemporaryDirectory() as temp:
            for variant in (others, self.rules + [first], [{**first, "编号": "F999"}, *others],
                            [{**first, "通过条件": "只需编译"}, *others],
                            [{**first, "条目": others[0]["条目"]}, *others]):
                with self.subTest(entry=variant[0]["编号"]), self.assertRaises(ValueError):
                    audit.contracts(self.previous, write(Path(temp) / "scope.tsv", audit.KEYS, variant))
            finding, *rest = self.observations
            for variant in (rest, self.observations + [finding], [{**finding, "编号": "F999"}, *rest],
                            [{**finding, "条目": rest[0]["条目"]}, *rest]):
                with self.subTest(entry=variant[0]["编号"]), self.assertRaises(ValueError):
                    audit.records(self.previous, write(Path(temp) / "rows.tsv", audit.RESULTS, variant))
        for field in ("origin", "detail"):
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "scope changed"):
                audit.contracts([replace(self.previous[0], **{field: "changed"}), *self.previous[1:]])

    def test_invalid_verdicts_and_circular_proofs_are_rejected(self):
        passed = {**self.observations[0], **dict.fromkeys(audit.REASONS, ""),
                  "实现状态": "已实现", "验证状态": "已验证",
                  "实现依据": "crates/heif-core/src/file_type.rs",
                  "验证依据": "crates/heif-core/tests/file_type.rs"}
        audit.check_result(passed)
        for fields in (
            {"实现状态": "未实现"}, {"核对结果": ""}, {"验证状态": "差异复现"},
            {"验证状态": "局部验证"}, {"验证状态": "无法判断"}, {"Rust 功能缺失": "未写"},
            {"实现状态": "部分实现", "Rust 功能缺失": "未写"}, {"范围内待验证": "待测"},
            {"实现依据": ""}, {"验证依据": ""}, {"验证依据": "docs/feature-audit.csv"},
            {"验证依据": "docs/p23/review.csv"}, {"验证依据": "docs/compatibility/features.csv"},
            {"实现依据": passed["验证依据"], "验证依据": passed["实现依据"]},
            {"验证依据": passed["实现依据"]}, {"验证依据": "docs/not-a-report.csv"},
            {"验证依据": "../outside.csv"}, {"实现依据": "crates/heif-core/src"},
        ):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                audit.check_result({**passed, **fields})
        audit.check_result({**passed, "实现状态": "未实现", "验证状态": "未验证", "实现依据": "",
                            "验证依据": "", "Rust 功能缺失": "缺实现"})
        audit.check_result({**passed, "验证状态": "差异复现", "原版问题": "对照行为不同"})


class EvidenceChecks(unittest.TestCase):
    folder = ROOT / "docs/feature-evidence"
    original = ROOT / "docs/p23"

    @classmethod
    def local(cls, name):
        # The quality report differs only in two tool identifiers. The digest below
        # is from the fresh run, not from the file used to reconstruct these bytes.
        if name == "p235-quality.csv":
            return (cls.original / name).read_bytes().replace(
                b"x265-3.5+1-f0c1022b6", b"x265-4.1+1-1d117be"
            ).replace(b"ffmpeg-6.1.1-3ubuntu5", b"ffmpeg-7.1.5-0+deb13u1")
        local = cls.folder / "x86_64" / name
        return (local if local.exists() else cls.original / name).read_bytes()

    def test_x86_replay_and_delta_fields(self):
        reports = read(self.folder / "p235-local.csv")
        self.assertEqual(len({r["file"] for r in reports}), len(reports))
        self.assertEqual(len(reports), 41)
        self.assertEqual(sum(int(r["rows"]) for r in reports), 6618)
        self.assertEqual(sum(r["reference_sha256"] == r["local_sha256"] for r in reports), 35)
        for r in reports:
            with self.subTest(file=r["file"]):
                filename = r["file"]
                self.assertRegex(filename, r"^p235-[a-z0-9-]+\.csv$")
                old = self.original / filename
                new = self.local(filename)
                self.assertEqual(sha256(old.read_bytes()).hexdigest(), r["reference_sha256"])
                self.assertEqual(sha256(new).hexdigest(), r["local_sha256"])
                a, b = read(old), list(csv.DictReader(StringIO(new.decode())))
                self.assertEqual(len(a), int(r["rows"]))
                self.assertEqual(list(a[0]), list(b[0]))
                delta = [(x, y) for x, y in zip(a, b, strict=True) if x != y]
                self.assertEqual(len(delta), int(r["changed_rows"]))
                self.assertEqual(sorted({k for x, y in delta for k in x if x[k] != y[k]}),
                                 r["changed_columns"].split())
                if filename == "p235-temporal.csv":
                    self.assertTrue(all(x["temporal_id"] == "1" for x, y in delta))

    def test_temporal_streams_use_their_own_reference(self):
        pairs = read(self.folder / "av1-temporal.csv")
        self.assertCountEqual([r["libaom"] for r in pairs], ["3.8.2", "3.12.1"])
        self.assertEqual(len({r["obu_sha256"] for r in pairs}), 2)
        self.assertEqual({r["dav1d"] for r in pairs}, {"1.5.1"})
        for pair in pairs:
            name = "p235-temporal.csv"
            data = (self.original / name).read_bytes() if pair["libaom"] == "3.8.2" else self.local(name)
            self.assertEqual(pair["temporal_sha256"], sha256(data).hexdigest())
            preview = self.local("p235-preview.csv")
            self.assertEqual(pair["preview_sha256"], sha256(preview).hexdigest())
            self.assertEqual(int(pair["matches"]), int(pair["frames"]))
            self.assertEqual(int(pair["frames"]), len(list(csv.DictReader(StringIO(data.decode())))))

    def test_reconstruction_by_setting_and_distinct_bitstream(self):
        raw = self.local("p235-quality.csv")
        table = list(csv.DictReader(StringIO(raw.decode())))
        labels = {"libde265": "x265-4.1+1-1d117be", "libde265-rs": "rs-vs-x265",
                  "ffmpeg": "ffmpeg-vs-x265"}
        summary = read(self.folder / "heic444-quality.csv")
        self.assertCountEqual([r["decoder"] for r in summary], labels)
        self.assertEqual(len(table), 2160)

        def settings(rows):
            return {(r["width"], r["height"], r["pattern"], r["depth"], r["q"]) for r in rows}

        for record in summary:
            label = labels[record["decoder"]]
            self.assertEqual(record["channel_report_sha256"], sha256(raw).hexdigest())
            rows = [r for r in table if r["decoder"] == label]
            self.assertEqual(Counter(r["channel"] for r in rows), {"Y": 120, "U": 120, "V": 120})
            self.assertEqual(len(settings(rows)), 120)
            self.assertEqual(len({r["annexb_sha256"] for r in rows}), 72)
            diff = [r for r in rows if int(r["changed"])]
            expected = {
                "settings": len(settings(rows)),
                "different_settings": len(settings(diff)),
                "unique_annexb": len({r["annexb_sha256"] for r in rows}),
                "different_annexb": len({r["annexb_sha256"] for r in diff}),
                "max_abs": max(int(r["max_abs"]) for r in rows),
            }
            for channel in "YUV":
                expected[channel + "_settings"] = len(settings(r for r in diff if r["channel"] == channel))
            for field, value in expected.items():
                self.assertEqual(int(record[field]), value, (label, field))

    def test_chroma_qp_control_replays_the_same_444_streams(self):
        raw = list(csv.DictReader(StringIO(self.local("p235-quality.csv").decode())))
        direct = read(self.folder / "heic444-qp.csv")
        by_input = {}
        for row in raw:
            if row["decoder"].startswith("x265-"):
                key = tuple(row[k] for k in ("width", "height", "pattern", "depth", "q", "annexb_sha256"))
                by_input.setdefault(key, {})[row["channel"]] = row
        self.assertEqual(len(direct), len(by_input))
        by_stream = {}
        changed = Counter()
        for row in direct:
            key = tuple(row[k] for k in ("width", "height", "pattern", "depth", "q", "annexb_sha256"))
            ref = by_input.pop(key)
            self.assertEqual("x265-" + row["x265"], ref["Y"]["decoder"])
            for channel in "YUV":
                self.assertEqual(row["diff_" + channel], ref[channel]["changed"])
            self.assertEqual(int(row["max_abs"]), max(int(r["max_abs"]) for r in ref.values()))
            control = row["x265_sha256"]
            self.assertRegex(control, r"^[0-9a-f]{64}$")
            for decoder in ("C", "logged", "qp51", "RS"):
                digest = row[decoder + "_sha256"]
                self.assertRegex(digest, r"^[0-9a-f]{64}$")
                self.assertEqual(row[decoder + "_diff"], str(int(digest != control)))
            self.assertEqual(row["C_sha256"], row["logged_sha256"])
            self.assertEqual(row["qp51_sha256"], control)
            self.assertEqual(row["RS_sha256"], control)
            peak = max(int(row[k]) for k in ("max_qPiCb", "max_qPiCr"))
            self.assertLessEqual(peak, 57)
            different = row["C_sha256"] != control
            self.assertEqual(different, int(row["max_abs"]) > 0)
            self.assertEqual(different, peak > 51)
            if different:
                changed[row["depth"]] += 1
            values = (peak, control, row["C_sha256"])
            self.assertEqual(by_stream.setdefault(key[-1], values), values)
        self.assertFalse(by_input)
        self.assertEqual(changed, {"8": 14, "10": 14, "12": 14})
        self.assertEqual(len(by_stream), 72)
        self.assertEqual(sum(a != b for _, a, b in by_stream.values()), 27)

    def test_public_replay_across_both_backends(self):
        tables = {"docs/c-read.csv": 357, "docs/c-sequences-public.csv": 119,
                  "docs/p23/sdk-wide.csv": 87, "docs/p23/sdk-rust.csv": 357}
        panels = read(self.folder / "public.csv")
        self.assertCountEqual([(r["backend"], r["report"]) for r in panels],
                              [(lib, path) for lib in ("libde265 1.1.3", "libde265-rs 0.1.2") for path in tables])
        for r in panels:
            path = ROOT / r["report"]
            self.assertEqual(sha256(path.read_bytes()).hexdigest(), r["sha256"])
            self.assertEqual(int(r["rows"]), len(read(path)))
            self.assertEqual(int(r["rows"]), tables[r["report"]])
        native = [r for r in read(ROOT / "docs/c-planes.csv")
                  if r["set"] == "HEIC" and r["original_native"].startswith("0/3 ")]
        self.assertEqual(len(native), 8)
        modes = read(self.folder / "heic444-public.csv")
        self.assertCountEqual([r["request"] for r in modes],
                              "native passthrough 444 native8 raw rgb-be rgb-le rgba-be rgba-le".split())
        for row in modes:
            for column in ("files", "wrapper_exact", "decoder_exact", "end_to_end_exact"):
                self.assertEqual(int(row[column]), len(native))

    def test_heic_decode_and_sps_rejection_are_separate_results(self):
        records = read(self.folder / "heic444.csv")
        source = (ROOT / "crates/heif-heic/tests/decode.rs").read_text()
        self.assertEqual({r["decoder"] for r in records}, {"libde265", "libde265-rs"})
        for decoder in ("libde265", "libde265-rs"):
            rows = [r for r in records if r["decoder"] == decoder]
            self.assertEqual(Counter(r["stage"] for r in rows), {"decode": 4, "SPS before backend": 1})
            self.assertEqual(len({r["test"] for r in rows}), len(rows))
            for r in rows:
                self.assertIn("fn " + r["test"] + "(", source)
                self.assertEqual(r["result"], "ok")
                self.assertEqual(r["stage"] == "SPS before backend",
                                 r["test"] == "reject_separately_coded_color_planes")
