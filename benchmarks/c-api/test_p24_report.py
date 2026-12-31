# SPDX-License-Identifier: LGPL-3.0-or-later
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from zipfile import ZipFile

from p219_report import digest, read, sequence_replay
from p24_support import platform_changes
from p219_sdks import tool
from p225_archives import checked_remotely
from p24_mobile import check_archive
from p24_packages import from_audit
from p24_report import ARCHES, PANELS, REPLAY, reconcile, stem, write

with patch.object(sys, "path", [str(Path(__file__).parent / "p24"), *sys.path]):
    from p24.cli import stable_output
    from p24.cli_plugins import payload
    from p24.public_write import check_edit


class P24Comparison(unittest.TestCase):
    def test_archive_reader_diagnostics(self):
        obj = "lib.a(member): no symbols\n"
        with patch("p219_sdks.subprocess.run") as run:
            run.return_value = subprocess.CompletedProcess([], 0, "symbols", obj)
            self.assertEqual(tool("nm", "-g", "lib.a"), "symbols")
            run.return_value = subprocess.CompletedProcess([], 1, "partial", obj + "unknown attribute\n")
            with self.assertRaisesRegex(ValueError, "unknown attribute"):
                tool("nm", "-g", "lib.a")
            run.return_value = subprocess.CompletedProcess([], 1, "partial", obj)
            with self.assertRaises(subprocess.CalledProcessError):
                tool("nm", "-g", "lib.a")
            run.return_value = subprocess.CompletedProcess([], 0, "", obj)
            with self.assertRaisesRegex(ValueError, "no symbols"):
                tool("readobj", "lib.a")

    def test_brand_only_write_does_not_change_media_or_groups(self):
        def atom(kind, data):
            return (len(data) + 8).to_bytes(4, "big") + kind + data

        def example(brand):
            return (atom(b"ftyp", b"heic\0\0\0\0mif1heic" + brand) +
                    atom(b"meta", bytes(4) + atom(b"grpl", b"groups") +
                         atom(b"dinf", b"local") + atom(b"idat", b"tile") +
                         atom(b"iref", bytes(4) + atom(b"thmb", bytes(6))) +
                         atom(b"iprp", atom(b"ipco", atom(b"irot", b"\x02")) +
                              atom(b"ipma", b"\x01\0\0\x01\0\0\0\x01\0\x01\0\x03\x01\x80\x01"))) +
                    b"\0\0\0\x01mdat" + (20).to_bytes(8, "big") + b"AVIF" +
                    b"\0\0\0\0mdatHEIC")

        before, after = example(b""), example(b"p024")
        self.assertEqual(check_edit(before, after), (1, 1))
        for data in (b"heic", b"mif1", b"groups", b"local", b"tile", b"AVIF", b"HEIC", b"p024"):
            with self.subTest(field=data), self.assertRaises(ValueError):
                check_edit(before, after.replace(data, b"x" * len(data), 1))
        for data in (b"thmb", b"irot", b"\0\x01\0\x03", b"\x80\x01"):
            with self.subTest(field=data), self.assertRaises(ValueError):
                check_edit(before, after.replace(data, bytes(len(data))))
        with self.assertRaises(ValueError):
            check_edit(before, after[:-14])

    def test_inventory(self):
        self.assertEqual(30, len(PANELS))
        self.assertEqual(4717, sum(n for n, _ in PANELS.values()))
        self.assertEqual(658, sum(PANELS[k][0] for k in REPLAY))

    def test_platform_changes_preserve_original_measurements(self):
        with (TemporaryDirectory() as tmp,
              patch.dict("p22_report.PANELS", {}, clear=True),
              patch.dict("p23_report.PANELS", {"p234-pool": (1, "id")}, clear=True),
              patch.dict(PANELS, {"p24-direct-linux": (1, "symbol")}, clear=True)):
            base = Path(tmp)
            paths = {arch: base / arch for arch in ARCHES}
            for arch, folder in paths.items():
                for phase in ("p23", "p24"):
                    (folder / phase).mkdir(parents=True)
                write(folder / "p23", "p234-pool", [
                    dict(id="0", before_hwm_kib=6, after_hwm_kib=10 + int(arch == "aarch64"), planes="ok")
                ])
                write(folder / "p24", "p24-direct-linux-" + arch, [
                    dict(symbol="call", target="linux-" + arch, count=2)
                ])
            platform_changes(paths, base)
            self.assertEqual(read(base / "platform-differences.csv"), [
                dict(phase="p23", panel="p234-pool", row_key="id=0", field="after_hwm_kib",
                     x86_64="10", aarch64="11")
            ])
            first, second = read(base / "platform-comparison.csv")
            self.assertEqual((first["different"], second["different"]), ("1", "0"))
            self.assertEqual(second["host_label"], "target")
            write(paths["x86_64"] / "p23", "p234-pool", [
                dict(id="0", before_hwm_kib=6, after_hwm_kib=10, planes="changed")
            ])
            with self.assertRaisesRegex(ValueError, "planes"):
                platform_changes(paths, base)

    def test_missing_duplicate_and_same_wrong(self):
        panel = "p24-open"
        rows = [dict(cra="5", ctts=v, clock="cfr", split="flat", pictures="14") for v in ("0", "1")]
        with TemporaryDirectory() as tmp, patch.dict(PANELS, {panel: (2, PANELS[panel][1])}, clear=True):
            root = Path(tmp)
            directories = [root / f"reports-{arch}/p24" for arch in ARCHES]
            for d in directories:
                d.mkdir(parents=True)

            def check():
                reconcile(root, root / "summary", root)

            write(root, panel, rows)
            write(directories[0], panel, rows)
            with self.assertRaisesRegex(ValueError, "panels"):
                check()
            write(directories[1], panel, rows[::-1])
            check()
            write(directories[1], panel, rows[:1] * 2)
            with self.assertRaisesRegex(ValueError, "distinct"):
                check()
            rows[0]["pictures"] = "13"
            for d in directories:
                write(d, panel, rows)
            with self.assertRaisesRegex(ValueError, "pictures"):
                check()

    def test_wrong_client_abi(self):
        panel = "p24-direct-linux"
        with TemporaryDirectory() as tmp, patch.dict(PANELS, {panel: (1, "symbol")}, clear=True):
            root = Path(tmp)
            for arch in ARCHES:
                dest = root / f"reports-{arch}/p24"
                dest.mkdir(parents=True)
                row = dict(target=f"linux-{arch}", symbol="heif_init", calls="3")
                write(root, stem(panel, arch), [row])
                write(dest, stem(panel, arch), [dict(row, target="linux-x86_64")])
            with self.assertRaisesRegex(ValueError, "native C client"):
                reconcile(root, root / "summary", root)

    def test_mdat_is_a_box_not_a_substring(self):
        box = b"\0\0\0\x0cmdatdata"
        self.assertEqual(payload(b"\0\0\0\x0cfreemdat" + box), b"data")
        for bad in (b"", box + box, box[:-1], b"\0\0\0\x08mdat"):
            with self.assertRaises(ValueError):
                payload(bad)

    def test_only_three_distinct_v4_component_ids_are_normalized(self):
        def ids(*numbers):
            return b"".join(f"urn:uuid:00112233-4455-4677-8899-{i:012x}\0".encode() for i in numbers)

        sample = ids(4, 5, 6)

        def stable(data):
            return stable_output(data, "uncompressed")

        self.assertEqual(stable(sample), stable(ids(10, 20, 30)))
        self.assertNotEqual(stable(sample), stable(sample + b"x"))
        self.assertEqual(stable_output(sample, "metadata"), sample)
        for bad in (ids(1, 2), ids(1, 2, 3, 4), ids(1, 2, 2), sample[:-1],
                    sample.replace(b"-4677", b"-3677"), sample.replace(b"-8899", b"-c899")):
            with self.assertRaises(ValueError):
                stable(bad)


class ReplayScope(unittest.TestCase):
    """Reject changes unrelated to the encoder even if both native runs agree."""

    def setUp(self):
        self.tmp = TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name) / "p135-observations.csv"
        self.plugin = self.path.with_name("p141b-plugin.csv")
        self.changes = []
        self.frames, self.packets = [], []
        for i in range(114):
            self.frames.append(dict(case="read-heic-4-rust-c", line=str(i), value="frame-1-y 40 aabbccdd 1"))
            self.changes.append(dict(panel=self.path.name, index=str(i), key=f"read-heic-4-rust-c/{i}",
                                     previous="aabbccdd", current="01234567"))
        for i in range(68):
            mode = "skip" if i == 0 else "read"
            self.packets.append(dict(writer="rust", format="heic", layout=str(i), mode=mode,
                                     original_packet_hash="11223344", rust_packet_hash="11223344"))
            self.changes.append(dict(panel=self.plugin.name, index=str(i), key=f"rust/heic/{i}/{mode}",
                                     previous="11223344/11223344",
                                     current="12345678/12345679" if i == 0 else "12345678/12345678"))
        write(self.path.parent, self.path.stem, self.frames)
        write(self.path.parent, self.plugin.stem, self.packets)
        for r in self.frames:
            r["value"] = "frame-1-y 40 01234567 1"
        for i, r in enumerate(self.packets):
            r.update(original_packet_hash="12345678", rust_packet_hash="12345679" if i == 0 else "12345678")

    def test_only_digest_column(self):
        def check():
            sequence_replay(self.path, self.frames, digest(self.path), self.changes)

        check()
        self.assertIn("01234567", self.frames[0]["value"])
        self.frames[0]["value"] = "frame-1-y 39 01234567 1"
        with self.assertRaisesRegex(ValueError, "unreviewed"):
            check()
        for line in ("frame-2-y 40 01234567 1", "frame-1-y 40 deadbeef 1", "frame-1-y"):
            self.frames[0]["value"] = line
            with self.assertRaisesRegex(ValueError, "unexpected frame"):
                check()
        self.frames[0].update(case="read-heic-4-original-c", value="frame-1-y 40 01234567 1")
        self.changes[0]["key"] = "read-heic-4-original-c/0"
        with self.assertRaisesRegex(ValueError, "unexpected frame"):
            check()

    def test_skip_exception_does_not_hide_disagreement(self):
        def check():
            sequence_replay(self.plugin, self.packets, digest(self.plugin), self.changes)

        check()
        self.packets[-1]["rust_packet_hash"] = "12345679"
        self.changes[-1]["current"] = "12345678/12345679"
        with self.assertRaisesRegex(ValueError, "unexpected plugin"):
            check()
        self.changes[-1] = self.changes[-2]
        with self.assertRaisesRegex(ValueError, "distinct"):
            check()


class UploadedSdk(unittest.TestCase):
    def test_mobile_audit_binds_archive_and_libraries(self):
        with TemporaryDirectory() as tmp:
            work = Path(tmp)
            archive, audit = work / "test.zip", work / "proof.zip"
            rev = "a" * 40
            (work / "COMMIT").write_text(rev)
            with ZipFile(archive, "w") as z:
                z.writestr("candidate.aar", b"test")
            proof = check_archive(archive, "android", rev, "sha256:" + digest(archive), work)
            with self.assertRaisesRegex(ValueError, "digest"):
                check_archive(archive, "android", rev, "e" * 64, work)
            with self.assertRaisesRegex(ValueError, "revision"):
                check_archive(archive, "android", "d" * 40, digest(archive), work)
            with self.assertRaisesRegex(ValueError, "package count"):
                check_archive(archive, "ios", rev, digest(archive), work)
            write(work, "receipt", [proof])
            write(work, "mobile-receipts", [proof])
            mobile = [
                dict(platform="android", arch=a, form=f, functions=465, objects=1, bytes=331,
                     link_codecs="none", on_demand="none", sha256="f"*64, package_sha256="4"*64, commit=rev)
                for a in ARCHES for f in ("shared", "static")
            ]
            write(work, "sdks", mobile)
            _, records = from_audit("android", work, rev)
            self.assertEqual(len(records), 4)
            with ZipFile(audit, "w") as z:
                for name in ("sdks.csv", "receipt.csv"):
                    z.write(work / name, name)
            row = dict(sha256=digest(archive), bytes=str(archive.stat().st_size), digest_source="hosted")

            def verify():
                return checked_remotely("android", row, audit, work, rev)

            self.assertEqual(verify(), {"android-0": "4" * 64})
            row["bytes"] = "0"
            with self.assertRaisesRegex(ValueError, "receipt"):
                verify()
            row["bytes"] = str(archive.stat().st_size)
            mobile[-1]["functions"] = 464
            write(work, "sdks", mobile)
            with self.assertRaisesRegex(ValueError, "library records"):
                verify()
            with self.assertRaisesRegex(ValueError, "incompatible library"):
                from_audit("android", work, rev)
