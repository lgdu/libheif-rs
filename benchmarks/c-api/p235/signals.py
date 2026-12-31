# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check both the signalled range/site and the phase of the reconstructed pixels."""

import numpy as np
from common import WORK, CODECS, LIBS, check, one, client, save, run, OK, fnv
from quality import annexb
import re
import subprocess


def trace(f, codec, *, color=False):
    run("./quality", "extract", f)
    cfg, packet = [(WORK / name).read_bytes() for name in ("q.config", "q.packet")]
    if codec == "avif":
        stream = (
            b"\x12\x00" + cfg[4:] + packet
            if not packet.startswith(b"\x12\x00")
            else packet[:2] + cfg[4:] + packet[2:]
        )
    else:
        stream = annexb(cfg, packet)
    proc = subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-hide_banner",
            "-v",
            "info",
            "-f",
            "obu" if codec == "avif" else "hevc",
            "-i",
            "pipe:0",
            "-c:v",
            "copy",
            "-bsf:v",
            "trace_headers",
            "-f",
            "null",
            "-",
        ],
        input=stream,
        capture_output=True,
        timeout=15,
    )
    err = proc.stderr.decode()
    check(proc.returncode == 0, err[-340:])
    return cfg, [
        line.split("]")[-1].strip()
        for line in err.splitlines()
        if re.search(
            (
                "colou?r_primaries|transfer_characteristics|matrix_coeff"
                if color
                else "chroma_loc|chroma_sample_(position|loc_type)|color_range|video_full_range_flag"
            ),
            line,
        )
    ]


def headers(name, codec, full, mono, site=None):
    cfg, fields = trace(name, codec)
    values = {}
    for line in fields:
        key = line.split()[1]
        values.setdefault(key, set()).add(int(line.split()[-1]))
    if codec == "avif":
        csp = {None: 0, 0: 1, 2: 2}[site]
        expected = {"color_range": {full}}
        if not mono:
            expected["chroma_sample_position"] = {csp}
        check(cfg[2] & 3 == csp, name, cfg[:4])
    else:
        expected = {
            "video_full_range_flag": {full},
            "chroma_loc_info_present_flag": {int(site is not None)},
        }
        if site is not None:
            for field in ("top", "bottom"):
                expected[f"chroma_sample_loc_type_{field}_field"] = {site}
    check(values == expected, name, values, expected)


def read(name, space, chroma, keep):
    results = []
    for side in LIBS:
        info = one(side, "signal", "read", name, space, chroma, keep)
        check(info[2] == OK and info[6:8] == ["0", "0"], name, info)
        results.append((info, (WORK / "signal.raw").read_bytes()))
    check(results[0] == results[1], name, results[0][0], results[1][0])
    return results[0]


def mono():
    rows = []
    for codec in CODECS:
        for full in (0, 1):
            x = np.arange(64)
            level = (x * 1023 + 31) // 63 if full else 64 + (x * 876 + 31) // 63
            y = np.tile(level, (64, 1)).astype("<u2")
            rgb = np.repeat(y[:, :, None], 3, axis=2)
            for side in LIBS:
                name = f"{side}-1-{full}.{codec}"
                client(side, "signal", codec, name, 1, full)
                headers(name, codec, full, True)
                for space, chroma, values in [
                    (99, 99, y),
                    (1, 14, rgb),
                    (1, 10, (rgb // 4).astype("u1")),
                ]:
                    info, raw = read(name, space, chroma, int(space == 99))
                    check(
                        info[:2] == ["10", f"0/0.1.13.6.{full}"]
                        and info[3] == (info[1] if space == 99 else "10/0"),
                        name,
                        info,
                    )
                    check(raw == values.tobytes(), name, info)
                    rows.append([codec, full, side, chroma, values.min(), values.max(), fnv(raw)])
    save("mono", "codec full writer chroma min max pixels", rows)


def pulse(d):
    v, u = np.indices((32, 32))
    data = np.concatenate(
        [np.full(4096, 512), *[np.where((u + v + i) % 7 == 1, 896, 128).reshape(-1) for i in (1, 2)]]
    )
    return (data * (1 << d) // 1024).astype("u1" if d == 8 else "<u2")


def expand(source, i):
    """Independent bilinear evaluation in continuous luma coordinates."""
    v, u = np.indices((64, 64))
    x = ((u - [0, 0.5, 0, 0.5, 0, 0.5][i]) / 2).clip(0, 31)
    y = ((v - [0.5, 0.5, 0, 0, 1, 1][i]) / 2).clip(0, 31)
    left = x.astype(int)
    t = y.astype(int)
    r = (left + 1).clip(0, 31)
    b = (t + 1).clip(0, 31)
    dx = x - left
    dy = y - t
    uv = source[4096:].reshape(2, 32, 32)
    data = (
        uv[:, t, left] * (1 - dx) * (1 - dy)
        + uv[:, b, left] * (1 - dx) * dy
        + uv[:, t, r] * dx * (1 - dy)
        + uv[:, b, r] * dx * dy
    )
    return source[:4096].tobytes() + (data + 0.5).astype(source.dtype).tobytes()


def positions():
    rows = []
    for codec in CODECS:
        for side in LIBS:
            for i in (0, 2):
                name = f"{side}-0-{i}.{codec}"
                client(side, "signal", codec, name, 0, i)
                # Neither original C codec propagates the in-memory hint.
                check((WORK / name).read_bytes() == (WORK / f"{side}-0-0.{codec}").read_bytes(), name)
                headers(name, codec, 1, False)
                info, native = read(name, 99, 99, 1)
                check(native == pulse(10).tobytes(), name, info)
                info, up = read(name, 0, 3, 0)
                check(up == expand(pulse(10), 1), name, info)
                rows.append([codec, side, i, "unspecified", fnv(native), fnv(up)])
    save("positions", "codec writer hint stream native c_444", rows)


def sites():
    for bits in (8, 10, 12):
        (WORK / f"pulse-{bits}.raw").write_bytes(pulse(bits).tobytes())
    rows = []
    for line in run(WORK / "sites", timeout=120):
        name, site = line.split(",")
        _, pos, depth = name.split(".")[0].split("-")
        codec = name.split(".")[1]
        i = int(site)
        bits = int(depth)
        check(pos == site, line)
        headers(name, codec, 1, False, i)
        img = pulse(bits)
        info, native = read(name, 99, 99, 1)
        check(native == img.tobytes() and info[0] == depth, name, info)
        _, c444 = read(name, 0, 3, 0)
        check(c444 == expand(img, 1), name, "C compatibility")
        up = (WORK / f"{name}.444").read_bytes()
        check(up == expand(img, i), name, "phase")
        rows.append([codec, bits, i, fnv(native), fnv(c444), fnv(up)])
    check(len(rows) == 24 == len(set(tuple(r[:3]) for r in rows)))
    save("sites", "codec bits h273 native c_444 explicit_444", rows)


if __name__ == "__main__":
    mono()
    positions()
    sites()
