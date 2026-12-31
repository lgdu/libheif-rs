# SPDX-License-Identifier: LGPL-3.0-or-later
"""Generate separate-plane HEVC NALs from genuine lossless monochrome x265 slices.

No payload bit is decoded or recoded here. Reframe the VPS/SPS and insert
colour_plane_id into each IDR header, retaining the original CABAC data.
"""
import re
import subprocess
from struct import pack
from boxes import Directory, ispe, pixi
from common import WORK, LIBS, OK, atom, check, one, run
from panels import save

START = bytes([0, 0, 0, 1])


def bits(unit):
    return "".join(f"{x:08b}" for x in unit.replace(b"\0\0\3", b"\0\0"))


def escape(s):
    b = bytearray()
    for i in range(0, len(s), 8):
        n = int(s[i:i+8].ljust(8, "0"), 2)
        if n <= 3 and b[-2:] == bytes(2):
            b.append(3)
        b.append(n)
    return bytes(b)


def ue(n):
    s = f"{n + 1:b}"
    return "0" * (len(s) - 1) + s


def arrays(config):
    p = 23
    for _ in range(config[22]):
        check(config[p+1:p+3] == b"\0\1")
        length = int.from_bytes(config[p+3:p+5], "big")
        yield config[p], config[p+5:p+5+length]
        p += 5 + length
    check(p == len(config))


def trace(data):
    result = subprocess.run(
        ["ffmpeg", "-hide_banner", "-loglevel", "info", "-f", "hevc", "-i", "pipe:0",
         "-map", "0:v:0", "-c:v", "copy", "-bsf:v", "trace_headers", "-f", "null", "-"],
        input=data, capture_output=True, timeout=10,
    )
    return result.stderr.decode(errors="replace")


def source(stem):
    c = (WORK / f"{stem}.heic.config").read_bytes()
    packet = (WORK / f"{stem}.heic.packet").read_bytes()
    check(c[16] & 3 == 0 and c[21] & 3 == 3 and c[22] == 3)
    check(int.from_bytes(packet[:4], "big") == len(packet) - 4)
    parts = list(arrays(c))
    text = trace(b"".join(START + p for _, p in parts) + START + packet[4:])
    check("slice_type" in text, text[-400:])
    align = int(re.findall(r"(\d+)\s+alignment_bit_equal_to_one", text)[0])
    s = bits(packet[4:])
    check(s[16] == "1" and s[18:22] == ue(0) + ue(2) and s[align] == "1")
    start = (align + 8) // 8 * 8
    frames = []
    for plane in range(3):
        prefix = s[:22] + f"{plane:02b}" + s[22:align+1]
        u = escape(prefix + "0" * (-len(prefix) % 8) + s[start:])
        check(bits(u)[(len(prefix) + 7) // 8 * 8:] == s[start:])
        frames.append(u)
    return c, parts, frames


def reframe(src, depth, crop, width):
    c, parts, frames = src
    config = bytearray(c[:23])
    config[16] |= 3
    config[21] = (config[21] & 252) | (width - 1)
    # Clear max_422chroma, max_420chroma and max_monochrome in the RExt
    # profile_tier_level of the configuration record and both parameter sets.
    check(c[1] & 31 == 4)
    config[6] &= 254
    config[7] &= 63
    window = "1" + "".join(map(ue, [1, 2, 2, 3])) if crop else "0"
    for typ, payload in parts:
        s = bits(payload)
        if typ & 63 in [32, 33]:
            begin = 48 if typ & 63 == 32 else 24
            check(s[begin:begin+96] == bits(c[1:13]))
            pt = "".join(f"{n:08b}" for n in config[1:13])
            s = s[:begin] + pt + s[begin+96:]
        if typ & 63 == 33:
            prefix = ue(0) + ue(0) + ue(64) * 2 + "0"
            check(s[120:].startswith(prefix), s[120:160])
            s = s[:120] + ue(0) + ue(3) + "1" + ue(64) * 2 + window + s[120+len(prefix):].rstrip("0")
        unit = escape(s)
        config += pack(">BH", typ, 1) + pack(">H", len(unit)) + unit
    packet = b"".join(len(unit).to_bytes(width, "big") + unit for unit in frames)
    size = (61, 59) if crop else (64, 64)
    d = Directory("heic")
    d.add(1, b"hvc1", packet, [ispe(*size), pixi(*[depth]*3), atom(b"hvcC", bytes(config))], essential=[2])
    return d.encode(), bytes(config), size


def main():
    run("./planes-rs", "prepare")
    results = []
    for depth in [8, 10, 12]:
        sources = {stem: source(stem) for stem in (f"flat{depth}", f"g{depth}")}
        for crop in [False, True]:
            for width in [1, 2, 4]:
                stem = f"flat{depth}" if width == 1 else f"g{depth}"
                src = sources[stem]
                data, config, size = reframe(src, depth, crop, width)
                path = WORK / f"separate-{depth}-{int(crop)}-{width}.heic"
                path.write_bytes(data)
                if width != 2:
                    trace_data = b"".join(START + b for _, b in arrays(config)) + b"".join(START + b for b in src[2])
                    text = trace(trace_data)
                    (WORK / "separate.h265").write_bytes(trace_data)
                    (WORK / "separate.trace").write_text(text)
                    def values(field):
                        return list(map(int, re.findall(r"\b" + field + r"\s+\S+ = (\d+)", text)))

                    for field, v in (("separate_colour_plane_flag", 1), ("chroma_format_idc", 3),
                                     ("pic_width_in_luma_samples", 64), ("pic_height_in_luma_samples", 64),
                                     ("conformance_window_flag", int(crop))):
                        check(set(values(field)) == {v}, field, text[-420:])
                    if crop:
                        for edge, v in zip(["left", "right", "top", "bottom"], [1, 2, 2, 3]):
                            check(set(values("conf_win_" + edge + "_offset")) == {v}, edge)
                    check(values("colour_plane_id") == [0, 1, 2], text[-550:])
                row = [depth, int(crop), width, *size]
                for side in LIBS:
                    info = one(side, "probe", path, "info", 0)
                    raw = WORK / "planes.raw"
                    decode = one(side, "probe", path, "decode", 1, 0, 0, 99, 99, raw)
                    check(info[:2] == [OK, OK] and decode[:2] == [OK, OK], side, info, decode)
                    check(decode[2].startswith(f"{size[0]}.{size[1]}."), decode)
                    match = "-"
                    if decode[5] == OK:
                        image = (WORK / f"{stem}.yuv").read_bytes()
                        step = 1 if depth == 8 else 2
                        if crop:
                            image = b"".join(image[(64*y+1)*step:(64*y+62)*step] for y in range(2, 61))
                        p = raw.read_bytes()
                        n = len(image)
                        check(len(p) == n * 3, len(p), n)
                        match = "".join("1" if p[k*n:k*n+n] == image else "0" for k in range(3))
                    row += [info[0], decode[5], match]
                check(row[5] == row[8] == OK and row[9:] == ["4/0", "-"], row)
                if width == 4:
                    check(row[6] == OK and row[7][1:] == "00", row)
                else:
                    check(row[6:8] == ["2/0", "-"], row)
                results.append(row)
    run("./planes-rs")
    save("separate", "depth crop nal_length width height upstream_read upstream_decode upstream_planes rust_read rust_decode rust_planes", results)


if __name__ == "__main__":
    main()
