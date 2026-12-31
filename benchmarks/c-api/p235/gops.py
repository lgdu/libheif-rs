# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay unequal x265 B pictures, input stalls and early finishes over the public encoder ABI."""

from functools import lru_cache
from itertools import accumulate
import json
import subprocess
from common import LIBS, OK, WORK, check, one, run, save


@lru_cache
def raw(mask):
    data = bytearray()
    for i in range(14):
        data.extend(
            (x + 2 * y + 16 * i) & 255 if mask else 18 + (x * 5 + y * 9 + 20 * i) % 215
            for y in range(64)
            for x in range(64)
        )
        if not mask:
            data.extend([97 + i] * 1024 + [163 - i] * 1024)
    return bytes(data)


def inspect(name, writer, order, cfr, short):
    # Observe the actual per-sample PTS independently of the edit-list repetitions.
    info = json.loads(
        "\n".join(
            run(
                "ffprobe",
                "-v",
                "error",
                "-ignore_editlist",
                "1",
                "-show_entries",
                "stream=index,codec_name,time_base:packet=stream_index,pts",
                "-of",
                "json",
                name,
            )
        )
    )
    check([(s["codec_name"], s["time_base"]) for s in info["streams"]] == [("hevc", "1/1000")] * 2, name)
    times = list(accumulate([40 + (0 if cfr else i % 4) for i in range(14)], initial=0))
    result = []
    for j, lane in enumerate(("color", "alpha")):
        actual = [p["pts"] for p in info["packets"] if p["stream_index"] == j]
        n = 14 - int(short == lane)
        check(len(actual) == n, name, lane, actual)
        if short:
            result.extend([n, "", "", ""])
            continue
        expected = [times[k] for k in order[j]]
        deltas = [abs(x - y) for x, y in zip(actual, expected, strict=True)]
        skew = writer == "upstream" and not cfr
        check((max(deltas) > 0) == skew and max(deltas) <= 7, name, lane, actual, expected)
        pixels = subprocess.check_output(
            [
                "ffmpeg",
                "-v",
                "error",
                "-xerror",
                "-ignore_editlist",
                "1",
                "-threads",
                "1",
                "-i",
                name,
                "-map",
                f"0:{j}",
                "-threads",
                "1",
                "-pix_fmt",
                "+",
                "-fps_mode",
                "passthrough",
                "-f",
                "rawvideo",
                "-",
            ],
            cwd=WORK,
            timeout=30,
        )
        check(pixels == raw(j), name, lane, len(pixels))
        result.extend([n, sum(x != 0 for x in deltas), max(deltas), 14])
    return result


def replay(key, flip, cfr, writer, short):
    if writer == "native":
        return key + ".heics", [""] * 10
    name = f"{key}-{writer}-{short}.heics"
    path = WORK / name
    if path.exists():
        path.unlink()
    mode = (
        "layered-"
        + ("flip" if flip else "main")
        + ("-cfr" if cfr else "-vfr")
        + ("-short-" + short if short else "")
    )
    result = one(writer, "p141d_alpha", mode, "heic", key + ".color", key + ".alpha", name)
    if not short:
        result = ["", "", *result]
    retry, write, *fields, freed, end = result
    err = "5/2006" if short and writer == "rust" else OK
    check(
        end == err
        and freed == "2"
        and (not short or retry == write == err)
        and path.exists() == (err == OK),
        name,
        result,
    )
    for i, lane in enumerate(("color", "alpha")):
        delay, got, flush = map(int, fields[3 * i : 3 * i + 3])
        check(delay == [7, 3][i ^ flip], name, result)
        expected = 14 - (short == lane)
        if short == "color" and i == 1 and writer == "rust":
            expected = 14 - delay
            check(flush == 0, name)
        elif writer == "rust":
            check(flush == delay + 1 - (short == lane), name)
        else:
            check(flush >= delay, name)
        check(got == expected, name, result)
    return name if err == OK else None, result


def compare():
    for line in run(WORK / "gops"):
        key, *orders = line.split(",")
        flip, cfr = map(int, key.split("-")[1:])
        order = [list(map(int, v.split("."))) for v in orders]
        check(
            len(order) == 2
            and order[0] != order[1]
            and all(sorted(v) == list(range(14)) for v in order),
            line,
        )
        for writer in ["native", *LIBS]:
            for short in [""] if writer == "native" else ["", "color", "alpha"]:
                name, events = replay(key, flip, cfr, writer, short)
                if not name:
                    yield [flip, cfr, writer, short, *orders, *events, *([""] * 16)]
                    continue
                physical = inspect(name, writer, order, cfr, short)
                for reader in LIBS:
                    received = one(reader, "lanes", name, cfr)
                    if reader == "rust":
                        if short or (writer == "upstream" and not cfr):
                            check(received == ["1", OK, "0", "0", "0", "0", "0"], name, received)
                        else:
                            check(received == ["2", "13/0", "28", "28", "28", "28", "2"], name, received)
                    else:
                        check(received[0] == "2" and received[1] in ("7/0", "13/0"), name, received)
                        if not short:
                            check(
                                received[2:5] == (["26", "26", "13"] if flip else ["26", "13", "26"]),
                                name,
                                received,
                            )
                            check(received[6] == "0", name, received)
                    yield [flip, cfr, writer, short, *orders, *events, *physical, reader, *received]


if __name__ == "__main__":
    save(
        "gops",
        "flip cfr writer missing color_order alpha_order retry write color_delay color_got color_end_calls alpha_delay alpha_got alpha_end_calls freed end color_packets pts_diff pts_max ffmpeg_color alpha_packets alpha_pts_diff alpha_pts_max ffmpeg_alpha reader bound status frames color_exact alpha_exact duration_exact both_tails",
        compare(),
    )
