# SPDX-License-Identifier: LGPL-3.0-or-later
"""Extract only fixture builders from libheif 1.23.7. No Catch2 test is linked."""
import re


def generate(tests, path):
    def lines(suite, start, end=None):
        text = (tests / (suite + ".cc")).read_text().splitlines()
        return "\n".join(text[start - 1:end]) + "\n"

    # Source positions are part of the pinned upstream test inventory. Keep
    # the original attribution in each private, generated translation unit.
    result = [lines("test_utils", 1, 25), lines("test_utils", 88, 101), lines("test_utils", 224)]
    builders = {
        "alpha_cycle_deadlock": (55, 206),
        "parallel_grid_deadlock": (64, 236, 512, 520, 555, 564),
        "overlay_amplification": (52, 275),
        "overlay_offsets": (57, 289),
        "tiling_combined_images": (63, 685),
        "transformation_amplification": (38, 179),
        "error_item_decode": (51, 177),
        "grid_tile_missing": (37, 392),
        "iden_declared_size": (35, 164),
        "entity_groups": (37, 92),
        "zero_length_memcpy": (43, 105),
        "derived_images_shared_input_threads": (52, 261),
        "decoded_bit_depth_mismatch": (47, 132),
        "sequence_raw_sample_errors": (58, 72),
        "sequence_urim_missing_uri": (46, 73),
        "sequence_no_decoder_output": (43, 236),
        "sequence_timing_overflow": (),
    }
    for suite, spans in builders.items():
        source = (tests / (suite + ".cc")).read_text()
        result.extend([source[:source.index("*/") + 2], f"namespace {suite} {{"])
        if suite.startswith("sequence_"):
            result.append("using namespace seqfile; using seqfile::append;")
        for a, b in zip(spans[::2], spans[1::2]):
            result.append(lines(suite, a, b))
        # Only copy the construction of the byte vector. No calls to the
        # reader, decoder or test assertions occur in these snippets.
        patterns = {
            "alpha_cycle_deadlock": r"auto data = build_file\(.*?;",
            "parallel_grid_deadlock": r"auto data = build_file\(.*?;",
            "overlay_amplification": r"auto data = build_.*?;",
            "sequence_timing_overflow": r"std::vector<uint8_t> file = build_sequence_file\(p\);",
            "sequence_raw_sample_errors": r"(?=LoadedTrack t;)",
        }
        if suite in patterns:
            result.append("Bytes make(int line) { switch (line) {")
            for m in re.finditer(r"^TEST_CASE\(.*?\)\s*\{", source, re.M):
                line = source.count("\n", 0, m.start()) + 1
                tail = source[m.end():].split("TEST_CASE(", 1)[0]
                body = tail[:re.search(patterns[suite], tail, re.S).end()]
                if re.search(r"\b(?:REQUIRE|CHECK|heif_decode_image|heif_context_\w+)\b", body):
                    raise ValueError(f"Unexpected behavior in {suite}:{line}")
                value = {"sequence_timing_overflow": "file",
                         "sequence_raw_sample_errors": "build_sequence_file(p)"}.get(suite, "data")
                result.append(f"case {line}: {{ {body}\nreturn {value}; }}")
            result.append("default: std::abort(); } }")
        result.append("}")
    header = "\n".join(result)
    if "TEST_CASE(" in header:
        raise ValueError("unexpected upstream test registration")
    path.write_text(header)
