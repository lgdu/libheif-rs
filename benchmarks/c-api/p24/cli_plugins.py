#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Repeat the five heif-enc format switches with the actual optional plugins."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from cli import chart, digest, env_for, execute
from panels import check, save


def payload(data):
    # Both writers store a single item. Compare the whole mdat without
    # assuming equal ftyp lengths or fixed file offsets.
    media = []
    while data:
        length = int.from_bytes(data[:4], "big")
        check(8 <= length <= len(data), "invalid box length", length)
        if data[4:8] == b"mdat":
            media.append(data[8:length])
        data = data[length:]
    check(len(media) == 1 and media[0], "invalid mdat")
    return media[0]


def jpeg_control(root, env, packet, width, height):
    # Independent decode of the unmodified JPEG extracted from the two
    # writers. This also covers a legitimate FF CB inside a quantizer.
    file = root / "payload.jpg"
    file.write_bytes(packet)
    code, raw, err = execute(root, env, "ffmpeg", "-v", "error", "-i", file, "-frames:v", "1",
                             "-f", "rawvideo", "-pix_fmt", "yuvj420p", "-")
    check(code == 0 and not err, "ffmpeg", code, err)
    check(len(raw) == width * height + 2 * ((width + 1)//2) * ((height + 1)//2), "jpeg size")
    return digest(raw)


def components(raw, width, height):
    rest = raw.removeprefix(f"projection 255\nimage {width} {height} 0\n".encode())
    planes = []
    for channel in range(1, 4):
        line, sep, rest = rest.partition(b"\n")
        check(sep and line.startswith(f"component {channel} ".encode()), "component header", line[:40])
        w, h, depth = map(int, line.split()[2:])
        check(w > 0 and h > 0 and depth == 8 and len(rest) >= w*h, line)
        planes.append(rest[:w*h])
        rest = rest[w*h:]
    check(not rest, "trailing component data")
    return b"".join(planes)


def compare_decoders(root, args, providers, codec, width, height, target, packet, native):
    if codec not in ("vvc", "htj2k"):
        return ("-", "-", "-", "-")
    control = []
    for lib, env in providers:
        status, decoded, errors = execute(root, env, args.reopen, lib / "libheif.so.1",
                                          target, "passthrough", "ffmpeg")
        check(status == 0, codec, status, errors[-240:])
        control.append(decoded)
    check(control[0] == control[1], "FFmpeg provider drift", codec, width)
    values = components(native, width, height)
    other = components(control[0], width, height)
    direct = "-"
    if codec == "htj2k":
        path = root / "payload.j2k"
        path.write_bytes(packet)
        status, raw, errors = execute(root, providers[0][1], args.openjpeg, "layers", path, "0", "0")
        check(not status and raw == values, codec, "OpenJPEG", width, errors[-240:])
        direct = digest(raw)
    elif args.control:
        for lib, env in providers:
            alt = dict(env, LD_LIBRARY_PATH=str(args.control) + ":" + env["LD_LIBRARY_PATH"])
            status, raw, errors = execute(root, alt, args.reopen, lib / "libheif.so.1", target, "passthrough")
            check(not status and raw == control[0], codec, "VVdeC control", width, errors[-240:])
            direct = digest(components(raw, width, height))
    delta = [abs(a - b) for a, b in zip(values, other, strict=True)]
    return digest(values), digest(other), direct, sum(x != 0 for x in delta)


def probe(root, args, providers, codec, width, height, quality):
    (root / "input.png").write_bytes(chart(width, height, False))
    words = ("--" + codec, "-q", str(quality), "-o", "out.heif", "input.png")
    target = root / "out.heif"
    encoded, outputs, sizes = [], [[], []], []
    upstream = "ok"
    for _, env in providers:
        target.unlink(missing_ok=True)
        code, out, err = execute(root, env, args.encoder, *words)
        check(code == 0 and not out and not err, codec, width, code, out, err[-256:])
        data = target.read_bytes()
        sizes.append(len(data))
        encoded.append(payload(data))
        nclx = b"\x00\x06\x00\x06\x00\x06\x80" if codec == "jpeg" else b"\x00\x01\x00\r\x00\x06\x80"
        check(b"colrnclx" + nclx in data, codec, "incorrect colr")
        for reader, (lib, renv) in enumerate(providers):
            for mode, opts in enumerate(((), ("passthrough",))):
                code, raw, err = execute(root, renv, args.reopen, lib / "libheif.so.1", target, *opts)
                if codec == "jpeg" and quality == 20 and not reader:
                    # libheif 1.23.7 scans DQT bytes as if they were standalone
                    # markers. Neither producer changes the standard table.
                    packet = encoded[-1]
                    check(packet[20:24] == b"\xff\xdb\x00C" and packet[70:72] == b"\xff\xcb"
                          and packet[158:160] == b"\xff\xc0", "unexpected DQT or SOF")
                    check(code == 2 and b"2/0 Invalid input: Unspecified: Invalid JPEG SOF header" in err,
                          codec, "unexpected upstream behavior", code, err[-256:])
                    upstream = "2/0-DQT"
                    continue
                check(not code and not err and b"component " in raw
                      and f"image {width} {height} 0\n".encode() in raw,
                      codec, width, reader, code, err[-256:])
                outputs[mode].append(raw)
    # An updated RPATH must not make both encoder runs load the same DLL.
    expected_delta = 0 if width == 127 and codec in ("avc", "vvc", "jpeg") else 4
    check(sizes[0] - sizes[1] == expected_delta, codec, width, "unexpected container sizes", sizes)
    check(encoded[0] == encoded[1], codec, width, "different codestreams", list(map(digest, encoded)))
    for group in outputs:
        check(len(group) == (4 if upstream == "ok" else 2) and len(set(group)) == 1,
              codec, width, list(map(digest, group)))
    check((outputs[0][0] != outputs[1][0]) == (codec == "jpeg"), codec, "unexpected color conversion")
    ffmpeg = jpeg_control(root, providers[0][1], encoded[0], width, height) if codec == "jpeg" else "-"
    controls = compare_decoders(root, args, providers, codec, width, height, target, encoded[0], outputs[1][0])
    return (codec, width, height, quality, *sizes, len(encoded[0]), digest(encoded[0]),
            upstream, sum(map(len, outputs)), digest(outputs[0][0]), digest(outputs[1][0]), ffmpeg, *controls)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("encoder", "original", "rust", "reopen", "plugins", "openjpeg"):
        parser.add_argument("--" + key, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--control", type=Path, help="directory of the ARM64 VVdeC no-alias build")
    args = parser.parse_args()
    libs = [(lib, dict(env_for(lib), LIBHEIF_PLUGIN_PATH=str(args.plugins))) for lib in (args.original, args.rust)]
    with TemporaryDirectory() as work:
        rows = [probe(Path(work), args, libs, codec, w, h, q)
                for w, h, q in ((128, 128, 50), (127, 95, 85), (66, 64, 95), (64, 48, 20))
                for codec in ("vvc", "avc", "jpeg", "jpeg2000", "htj2k")]
    save("cli-plugins", "codec width height quality original_bytes rust_bytes payload_bytes payload_sha256 "
         "original_read successful_reads default_sha256 passthrough_sha256 ffmpeg_jpeg_sha256 "
         "samples_sha256 ffmpeg_samples_sha256 control_samples_sha256 different_from_ffmpeg", rows)
