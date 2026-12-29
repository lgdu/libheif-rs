#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check Linux job reports against the previous inventory, including optional P14.1 suites."""
from argparse import ArgumentParser
from collections import Counter
import csv
import hashlib
import io
from pathlib import Path
import math
import re

DOCS = Path(__file__).resolve().parents[3] / "docs"
CAPTURE = {"plugin": 144, "encoder": 16, "modules": 36, "sensor": 62, "camera": 108}
WINDOW = {"alpha": 30, "nal": 15, "modules": 20}
STREAM = {"stream": 8, "drain": 40, "covers": 4}
PANELS = ("linux-summary", "reports-aarch64", "reports-x86_64")
TIMING = {"original_median_ns", "original_peak_kib", "rust_median_ns", "rust_peak_kib"}


def read(path):
    with path.open(encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def functional(rows):
    return [{k: v for k, v in r.items() if k not in TIMING} for r in rows]


def check_capture(suite, rows):
    assert len(rows) == CAPTURE[suite], (suite, len(rows))
    if suite == "plugin":
        assert Counter(r["result"] for r in rows) == {"exact": 132, "raw-resync": 12}
        for r in rows:
            assert (r["result"] == "raw-resync") == (r["mode"] == "skip")
            assert r["rust_freed"] == r["rust_opened"]
            if r["result"] == "exact":
                assert all(v == r[k.replace("original_", "rust_", 1)]
                           for k, v in r.items() if k.startswith("original_"))
    elif suite == "encoder":
        assert sum(r["error"] == "0/0" for r in rows) == 8
        for r in rows:
            assert r["starts"] == r["frees"] == "1"
            if r["mode"] in ("explicit", "implicit", "reorder"):
                assert r["packets"] == r["frames"] == "4"
                assert [v.split(".")[0] for v in r["rust"].split()] == ["40", "41", "42", "43"]
    elif suite == "modules":
        assert len({(r["writer"], r["encoder"], r["gop"], r["reader"], r["decoder"]) for r in rows}) == 36
        assert all(len(r["duration_yuv"].split()) == 8 for r in rows)
    elif suite == "sensor":
        assert Counter(r["payloads"] for r in rows) == {"exact": 42, "": 14, "RGB scope": 6}
        assert sum(r["observation"] == "rejected 4/0" for r in rows) == 14
    elif suite == "camera":
        assert Counter(r["operation"] for r in rows) == {"write": 36, "convert": 72}
        for case in {"signed", "singular", "q31", "isotropic", "uuid", "transformed"}:
            matching = [r["camera_sha256"] for r in rows if r["case"] == case]
            assert len(matching) == 18 and len(set(matching)) == 1, case


def check_stream(suite, rows):
    assert len(rows) == STREAM[suite], (suite, len(rows))
    if suite == "covers":
        assert {(r["codec"], r["policy"]) for r in rows} == {
            (c, p) for c in ("AVIF", "HEIC") for p in ("time", "sync")
        }
        for r in rows:
            assert int(r["packets"]) == int(r["matching_frames"]) == (24 if r["codec"] == "HEIC" else 95)
            assert int(r["fragments"]) == (5 if r["policy"] == "time" else 1)
            assert int(r["cover_bytes"]) > 0 and len(r["transcript_sha256"]) == 64
    elif suite == "stream":
        assert {(r["case"], r["policy"]) for r in rows} == {
            (c, p) for c in ("av1", "av1-pcm", "hevc", "hevc-pcm") for p in ("rust", "sync")
        }
        for r in rows:
            assert r["packets"] == ("23" if r["case"].endswith("-pcm") else "8")
            assert r["original_direct"] == "2/0"
            assert all(r[k] == "8" for k in ("frames", "frame_seeks", "timestamp_seeks",
                                             "ffmpeg_frames", "ffprobe_pts_dts", "original_after_export"))
    else:
        assert {(r["writer"], r["codec"], r["layout"], r["mode"]) for r in rows} == {
            (w, c, layout, mode) for w in ("original", "rust") for c in ("avif", "heic")
            for layout in ("single", "mixed") for mode in ("delayed", "drain", "reorder", "once", "resume")
        }
        for r in rows:
            assert r["end"] == "13/0" and r["opened"] == r["freed"] and int(r["opened"]) > 0
            assert r["timeline"].count(".F") == int(r["frames"]) == (3 if r["mode"] == "once" else 6)
            assert ("pause" in r["timeline"]) == (r["mode"] == "resume")


def check_window(suite, rows):
    assert len(rows) == WINDOW[suite], (suite, len(rows))
    outcomes = Counter(r["result"] for r in rows)
    if suite == "alpha":
        assert outcomes == {"exact": 16, "rejected": 12, "upstream-pts-skew": 2}, outcomes
        assert sum(int(r["plugin_comparisons"]) for r in rows) == 12
        assert sum(int(r["ffmpeg_frame_pairs"]) for r in rows) == 72
        for r in rows:
            assert r["original_frames"] == r["rust_frames"] == ("8" if r["result"] == "exact" else "0")
            if r["result"] == "upstream-pts-skew":
                assert (r["format"], r["writer"]) == ("heic", "original")
                assert "0 83 39 123" in (r["color_pts"], r["alpha_pts"])
            if r["writer"] == "rust" and r["mode"] in ("color-b", "alpha-b"):
                assert {r["color_pts"], r["alpha_pts"]} == {"0 81 40 123", "0 40 81 123"}
    elif suite == "modules":
        assert outcomes["exact"] == 12 and outcomes["reference"] + outcomes["upstream-pts-skew"] == 8
        for r in rows:
            assert r["color_bytes"] == "24576" and r["alpha_bytes"] == "16384"
            assert (r["result"] == "exact") == (r["writer"] == "rust")
            if r["mode"] == "pair":
                assert int(r["color_id"]) + int(r["alpha_id"]) == 5
            assert (r["has_alpha"] == "0") == (r["handler"] == "video" and r["writer"] == "original")
    else:
        assert outcomes == {"exact": 3, "normalized": 8, "headers-only": 4}, outcomes
        for layout, codec in {("still", "hevc"), ("sequence", "hevc"), ("sequence", "avc"), ("sequence", "vvc")}:
            cases = [r for r in rows if (r["layout"], r["codec"]) == (layout, codec)]
            assert len(cases) == (3 if layout == "still" else 4)
            assert len({r["plugin_sha256"] for r in cases}) == 1
            assert len({r["ffmpeg_y_sha256"] for r in cases}) == 1
            assert bool(cases[0]["ffmpeg_y_sha256"]) == (codec != "vvc")


def final_tests(folder, p18=False):
    # Require all test groups and identical names on both platforms.
    def passed(name, groups, filtered=0):
        text = (folder / name).read_text()
        totals = sorted(map(int, re.findall(
            rf"^test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; {filtered} filtered out;",
            text, re.M)))
        names = re.findall(r"^test (.+) \.\.\. ok$", text, re.M)
        assert totals in groups and sum(totals) == len(names) == len(set(names)), (folder, name, totals)
        assert text.count("test result:") == len(totals), (folder, name)
        return set(names)

    ports = folder / "p155-ports.csv"
    p15 = ports.exists()
    raw = passed("p141-tests.txt", [[5 if p15 else 4, 6, 8, 11]])
    sync = passed("p141c-tests.txt", [[7, 7, 7, 12]])
    window = passed("p141d-tests.txt", [[9]])
    decode = passed("p141e-tests.txt", [[2]])
    capture = passed("p141e-capture.txt", [[6]])
    capi = passed("capi.txt", [[124 if p18 else 123 if p15 else 47]])
    if p18:
        assert sum(n.endswith("::normalized_yuv_noop_preserves_independent_alpha") for n in capi) == 1
    if p15:
        expected = Path(__file__).resolve().parents[3] / "docs/p15/ports.csv"
        assert ports.read_bytes() == expected.read_bytes(), "P15 test identities or outcomes changed"
        assert "compact_and_wide_order_preserve_interval_edges_and_packet_order" in raw
    layout = passed("p142-layout.txt", [[2, 6]])
    legacy = passed("p142-legacy.txt", [[2]], r"\d+" if p15 else 28)
    assert {"mask_grid_rejects_cycles_wrong_identity_and_incomplete_coverage",
            "canvas_prototype_keeps_subsampled_tile_offsets_and_rejects_bad_layouts"} <= layout
    assert any(n.endswith("legacy_read_requires_an_unambiguous_local_single_track") for n in legacy)
    assert any(n.endswith("mini_payload_charges_both_limits_and_releases_after_use") for n in capi)
    assert {"physical_iteration_checks_reordered_timing_before_emitting",
            "multi_extent_cover_gathers_only_referenced_bytes_across_media_boxes"} <= raw
    assert {"cra_without_leading_pictures_is_a_restart_but_even_late_rasl_and_radl_veto_it",
            "combined_roll_and_prol_keep_separate_namespaces_and_require_the_longer_preroll",
            "joint_fragmentation_merges_visual_cuts_requiring_audio_preroll"} <= sync
    assert "display_geometry_does_not_change_decoded_dimensions" in window
    assert decode == {"window_restart_and_auxiliary_output", "dependent_fragments_join_only_within_the_budget"}
    assert {"incremental_bayer_and_custom_component_snapshots", "odd_storage_tile_requires_local_bayer_phase"} <= capture
    assert {"private_and_bayer_crop_survives_native_slots",
            "crop_rephases_polarization_and_gathers_native_nuc_values"} <= {n.split("::")[-1] for n in capi}
    extra = {"group_waits_for_media_across_complete_intervening_boxes",
             "window_and_writer_share_cra_restart_and_dependency_checks",
             "vfr_cut_preserves_last_display_duration_across_hidden_packets_and_switches"}
    assert (len(sync), len(window), len(extra & (sync | window))) == (33, 9, 3)
    return raw, sync, window, decode, capture, capi, layout, legacy


def verify_p15_plugins(arch, rows):
    # P15 groups three contiguous HEVC samples into one chunk. Both readers
    # now inject parameter sets at the chunk start and after a decoder reset.
    # Only the two packet digests of the reviewed modes may change.
    old = [{k: v for k, v in r.items() if k != "arch"}
           for r in read(DOCS / "p141b/plugin.csv") if r["arch"] == arch]
    edits = read(DOCS / "p15/plugin-changes.csv")
    fields = ("writer", "format", "layout", "mode", "result")
    changes = {tuple(r[k] for k in fields): r for r in edits}
    assert len(old) == 144 and len(changes) == len(edits) == 12
    for row in old:
        change = changes.pop(tuple(row[k] for k in fields), None)
        if change is None:
            continue
        assert row["writer"] == "rust" and row["format"] == "heic"
        assert row["layout"] in ("single", "budget")
        for reader in ("original", "rust"):
            name = reader + "_packet_hash"
            assert row[name] == change["p14_" + reader] != change["p15_" + reader]
            row[name] = change["p15_" + reader]
    assert not changes and rows == old, f"Review plugin results on {arch}"
    check_capture("plugin", rows)


def verify(root, capture=False, stream=False, window=False, final=False, baseline=None, p15=False, p16=False, p17=False, p18=False, p19=False):
    final = final or p15 or p16 or p17 or p18 or p19
    base = "p18" if p19 else "p17" if p18 else "p16" if p17 else "p15" if p16 else "p14" if p15 else "p141d" if final else "p141c" if window else "p141b" if stream else "p141" if capture else "p140"
    suites = WINDOW if window else STREAM if stream else CAPTURE if capture else {}
    prefix = "p141d-" if window else "p141c-" if stream else "p141b-"
    previous = {(r["panel"], r["file"]): r for r in read(DOCS / base / "regression.csv")}
    merged = {name: [] for name in suites}
    rgb = read(DOCS / "p13-rgb8.csv")
    output = io.StringIO()
    writer = csv.writer(output, lineterminator="\n")
    writer.writerow(["panel", "file", "rows", "sha256", f"identical_to_{base}"])
    seen = set()
    checks = None
    changed = []
    for panel in PANELS:
        folder = root / panel
        if (p15 or p16 or p17 or p18 or p19) and panel != "linux-summary":
            assert (folder / "p155-ports.csv").is_file(), f"Missing P15 results for {panel}"
        for path in sorted(folder.rglob("*.csv")):
            name = str(path.relative_to(folder))
            key = panel, name
            rows = read(path)
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            if p15 and name == "p155-ports.csv" and panel != "linux-summary":
                assert len(rows) == 144 and path.read_bytes() == (DOCS / "p15/ports.csv").read_bytes(), key
                writer.writerow([panel, name, len(rows), digest, "new"])
                continue
            if suites and name.startswith(prefix):
                arch = panel.removeprefix("reports-")
                suite = path.stem.removeprefix(prefix)
                assert arch in ("aarch64", "x86_64") and suite in merged
                (check_window if window else check_stream if stream else check_capture)(suite, rows)
                assert all(row.get("arch", arch) == arch for row in rows)
                merged[suite].extend({"arch": arch, **row} for row in rows)
                writer.writerow([panel, name, len(rows), digest, "new"])
                continue
            assert key in previous, f"Review new table {key}"
            before = previous[key]
            assert len(rows) == int(before["rows"]), key
            same = digest == before["sha256"]
            if not same:
                changed.append(key)
            if final and baseline is not None:
                original = baseline / panel / name
                assert hashlib.sha256(original.read_bytes()).hexdigest() == before["sha256"], original
            if p15 and name == "p141b-plugin.csv" and panel != "linux-summary":
                verify_p15_plugins(panel.removeprefix("reports-"), rows)
            elif p18 and key == ("linux-summary", "p13-native.csv"):
                native = read(original) if baseline is not None else read(DOCS / "p17/native.csv")
                assert all(r["rust_tests"] == "123" for r in native), key
                assert rows == [dict(r, rust_tests="124") for r in native], key
            elif final and not (p16 or p17 or p18 or p19) and key == ("linux-summary", "p13-native.csv"):
                native = read(original) if baseline is not None else read(
                    DOCS / ("p14/native.csv" if p15 else "p13-native.csv"))
                assert rows == [dict(row, rust_tests="123" if p15 else "47") for row in native], key
            elif window and key == ("linux-summary", "p13-native.csv"):
                # Two NAL tests, independent Alpha ordering and a retained
                # input lifetime check are new. Pin every other cell.
                native = read(DOCS / "p13-native.csv")
                assert all(row["rust_tests"] == "40" for row in native)
                assert rows == [dict(row, rust_tests="44") for row in native]
            elif name in {"p13-rgb8.csv", "c-rgb8.csv"}:
                rgb_rows = rgb if panel == "linux-summary" else [
                    r for r in rgb if panel == "reports-" + r["arch"]
                ]
                assert functional(rows) == functional(rgb_rows), key
                if final:
                    assert all(TIMING <= set(row) and all(0 < float(row[k]) < math.inf for k in TIMING)
                               for row in rows), key
                    if baseline is not None:
                        assert functional(rows) == functional(read(original)), key
            else:
                assert same, f"Review new results for {key}"
            writer.writerow([panel, name, len(rows), digest, int(same)])
            seen.add(key)
        if panel == "linux-summary":
            continue
        for name in ["c-read.csv", "p13-installed.csv"]:
            states = Counter((r["set"], r["result"]) for r in read(folder / name))
            assert states == {
                ("HEIC", "exact"): 103, ("HEIC", "both-rejected"): 3,
                ("AVIF", "exact"): 247, ("AVIF", "both-rejected"): 3, ("AVIF", "only-rust"): 1,
            }, (panel, name, states)
        frames = Counter((r["codec"], r["comparison"]) for r in read(folder / "c-sequences-public.csv"))
        assert frames == {("HEIC", "exact"): 24, ("AVIF", "exact"): 95}
        if final:
            current = final_tests(folder, p18 or p19)
            if p19 and baseline is not None:
                assert current == final_tests(baseline / panel, True), "Native test identities changed"
            if p18 and baseline is not None:
                prior = final_tests(baseline / panel)
                assert all(old == new for i, (old, new) in enumerate(zip(prior, current)) if i != 5)
                assert prior[5] < current[5] and len(current[5] - prior[5]) == 1
            assert checks is None or checks == current, "Native test names differ across platforms"
            checks = current
        else:
            tests = (folder / "p141-tests.txt").read_text()
            totals = re.findall(r"test result: ok\. (\d+) passed; 0 failed; 0 ignored;", tests)
            assert sorted(map(int, totals)) == [3, 6, 8, 10], (panel, totals)
        encoded = read(folder / "c-encode.csv") + read(folder / "c-encode-public.csv")
        assert len(encoded) == 58 and all(r["same_file"] == r["same_pixels"] == "1" for r in encoded)
        if stream or window:
            tests = (folder / "p141c-tests.txt").read_text()
            totals = re.findall(r"test result: ok\. (\d+) passed; 0 failed; 0 ignored;", tests)
            assert sorted(map(int, totals)) == [5, 7, 7, 9], (panel, totals)
        if window:
            assert "test result: ok. 44 passed; 0 failed; 0 ignored;" in (folder / "capi.txt").read_text()
            tests = (folder / "p141d-tests.txt").read_text()
            assert "test result: ok. 7 passed; 0 failed; 0 ignored;" in tests
        if final:
            print(panel, "357 inputs, 119 frames, 58 encodes,", sum(map(len, checks[:4])),
                  "sequence tests,", len(checks[4]), "capture tests,", len(checks[5]), "C API tests,",
                  len(checks[6]) + len(checks[7]), "layout and legacy tests")
        else:
            print(panel, "357 inputs, 119 frames, 58 encodes,", 62 if window else 55 if stream else 27, "sequence tests")
    assert seen == set(previous), set(previous) - seen
    if final:
        print(f"{len(seen) - len(changed)}/{len(seen)} reports identical to {base}. Reviewed changes", changed)
    results = {"regression.csv": output.getvalue()}
    if final:
        results["native.csv"] = (root / "linux-summary/p13-native.csv").read_text()
    for name, rows in merged.items():
        assert len(rows) == 2 * suites[name]
        left, right = ([{k: v for k, v in r.items() if k != "arch"}
                        for r in rows if r["arch"] == arch] for arch in ("aarch64", "x86_64"))
        assert left == right, f"Review cross-platform differences for {name}"
        table = io.StringIO()
        csv_rows = csv.DictWriter(table, fieldnames=list(rows[0]), lineterminator="\n")
        csv_rows.writeheader()
        csv_rows.writerows(rows)
        results[name + ".csv"] = table.getvalue()
    return results


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="Contains " + ", ".join(PANELS))
    parser.add_argument("--check", action="store_true", help="Compare the exact archived run, including timings")
    parser.add_argument("--baseline", type=Path, help="Also check raw CSV files from the previous stage against the archived hashes")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--p19", action="store_true", help="P19 against P18, including unchanged native test identities")
    group.add_argument("--p18", action="store_true", help="P18 against P17 with identical functional checks")
    group.add_argument("--p17", action="store_true", help="P17 against P16 with identical functional checks")
    group.add_argument("--p16", action="store_true", help="P16 against P15, including independent Rust ports")
    group.add_argument("--p15", action="store_true", help="P15 against P14, including independent Rust ports")
    group.add_argument("--final", action="store_true", help="P14 final against P14.1d, including window and capture tests")
    group.add_argument("--window", action="store_true", help="P14.1 batch four, bounded packets, Alpha and NAL")
    group.add_argument("--stream", action="store_true", help="P14.1 batch three, segmented input and drain")
    group.add_argument("--capture", action="store_true", help="P14.1 batch two, including five plugin/capture reports")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Assertions must be enabled")
    if args.baseline is not None and not (args.final or args.p15 or args.p16 or args.p17 or args.p18 or args.p19):
        parser.error("--baseline requires --final, --p15, --p16, --p17, --p18 or --p19")
    folder = DOCS / ("p19" if args.p19 else "p18" if args.p18 else "p17" if args.p17 else "p16" if args.p16 else "p15" if args.p15 else "p14" if args.final else "p141d" if args.window else "p141c" if args.stream else "p141b" if args.capture else "p141")
    for name, data in verify(args.root, args.capture, args.stream, args.window, args.final, args.baseline, args.p15, args.p16, args.p17, args.p18, args.p19).items():
        path = folder / name
        if args.check:
            if data != path.read_text():
                raise SystemExit(f"The run differs from {path}")
        else:
            folder.mkdir(exist_ok=True)
            path.write_text(data)
