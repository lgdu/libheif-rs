# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check raw samples, decoder ABI framing and decoded luma at each NAL prefix width."""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
from struct import pack
import subprocess
from tempfile import TemporaryDirectory

from relation_cases import SAMPLES, atom, require


def sample(codec, width):
    if codec == "hevc":
        _, _, cfg, unit = SAMPLES["heic"]
        record = bytearray.fromhex(cfg)
        record[21] = (record[21] & 0xfc) | (width - 1)
        unit = bytes.fromhex(unit)[4:]
        config = atom(b"hvcC", record)
    elif codec == "avc":
        # FFmpeg libx264, lavfi color=c=blue:s=64x64, bframes=0:keyint=1.
        record = bytearray.fromhex("0164100affe100136764100aacb884d8088000000300800000190201000568ee0f2c8bfdf8f800")
        record[4] = 0xfc | (width - 1)
        unit = bytes.fromhex("65888404bffee8c9fccb2d79e6751a89965a0f95a71cc23d1d23feb907664bc821c159078b89c1")
        config = atom(b"avcC", record)
    else:
        # Minimal VVC headers from heif-core/tests/vvc.rs, framing only.
        sps = bytes.fromhex("0079002b026900000301000003000003008204138802046d8213628854304006810400100000030010000003019188")
        pps = bytes.fromhex("0081000041020898092620")
        unit = bytes.fromhex("0041c0")
        config = atom(b"vvcC", bytes(4), bytes([0xf8 | (width - 1) << 1, 2]),
                      pack(">BHH", 0x8f, 1, len(sps)), sps, pack(">BHH", 0x90, 1, len(pps)), pps)
    return config, len(unit).to_bytes(width, "big") + unit


def still(config, unit):
    ftyp = atom(b"ftyp", b"heic", bytes(4), b"heicmif1")
    hdlr = atom(b"hdlr", bytes(8), b"pict", bytes(13))
    pitm = atom(b"pitm", pack(">IH", 0, 1))
    iloc = atom(b"iloc", pack(">I6H2I", 1 << 24, 0x4400, 1, 1, 1, 0, 1, 0, len(unit)))
    iinf = atom(b"iinf", pack(">IH", 0, 1), atom(b"infe", pack(">IHH4sB", 2 << 24, 1, 0, b"hvc1", 0)))
    props = atom(b"ipco", atom(b"ispe", pack(">III", 0, 64, 64)), atom(b"pixi", bytes(4), b"\x01\x08"), config)
    ipma = atom(b"ipma", pack(">IIHB", 0, 1, 1, 3), b"\x81\x82\x83")
    return ftyp + atom(b"meta", bytes(4), hdlr, pitm, iloc, iinf, atom(b"iprp", props, ipma), atom(b"idat", unit))


def movie(codec, widths):
    kind = {"hevc": b"hvc1", "avc": b"avc1", "vvc": b"vvc1"}[codec]
    ftyp = atom(b"ftyp", b"msf1", bytes(4), b"msf1iso8", kind)
    matrix = pack(">9I", 65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30)
    mvhd = atom(b"mvhd", bytes(12), pack(">IIIH", 1000, 120, 65536, 256), bytes(10),
                matrix, bytes(24), pack(">I", 2))
    tkhd = atom(b"tkhd", pack(">6I", 3, 0, 0, 1, 0, 120), bytes(16), matrix, pack(">HHHH", 64, 0, 64, 0))
    mdhd = atom(b"mdhd", bytes(12), pack(">IIHH", 1000, 120, 0x55c4, 0))
    hdlr = atom(b"hdlr", bytes(8), b"pict", bytes(13))
    dinf = atom(b"dinf", atom(b"dref", pack(">II", 0, 1), atom(b"url ", pack(">I", 1))))
    samples = [sample(codec, w)[1] for w in widths]
    entries = []
    descriptions = list(dict.fromkeys(widths))
    for width in descriptions:
        entries.append(atom(kind, bytes(6), b"\0\1", bytes(16), pack(">HHIIIH", 64, 64, 72 << 16, 72 << 16, 0, 1),
                            bytes(32), pack(">HH", 24, 65535), sample(codec, width)[0]))
    stsd = atom(b"stsd", pack(">II", 0, len(entries)), *entries)
    stts = atom(b"stts", pack(">IIII", 0, 1, 3, 40))
    stsz = atom(b"stsz", pack(">IIIIII", 0, 0, 3, *map(len, samples)))
    stsc = atom(b"stsc", pack(">II", 0, 3),
                *(pack(">III", i+1, 1, descriptions.index(w)+1) for i, w in enumerate(widths)))
    stco = atom(b"stco", pack(">II", 0, 3),
                *(pack(">I", len(ftyp)+8+sum(map(len, samples[:i]))) for i in range(3)))
    minf = atom(b"minf", atom(b"vmhd", pack(">I", 1), bytes(8)), dinf, atom(b"stbl", stsd, stts, stsc, stsz, stco))
    moov = atom(b"moov", mvhd, atom(b"trak", tkhd, atom(b"mdia", mdhd, hdlr, minf)))
    return ftyp + atom(b"mdat", *samples) + moov


def packets(blob):
    while blob:
        n = int.from_bytes(blob[:2], "big")
        require(n and len(blob) >= n + 2, "incomplete C sample")
        yield blob[2:2+n]
        blob = blob[2+n:]


def annex_b(blob):
    out = bytearray()
    for packet in packets(blob):
        while packet:
            size = int.from_bytes(packet[:4], "big")
            require(size and size+4 <= len(packet), "bad normalized NAL")
            out.extend(b"\0\0\0\1" + packet[4:4+size])
            packet = packet[4+size:]
    return bytes(out)


def ffmpeg(source, data=None):
    return subprocess.check_output(["ffmpeg", "-v", "error", "-threads", "1", *source, "-map", "0:v",
                                    "-vf", "extractplanes=y", "-threads", "1", "-f", "rawvideo", "-"],
                                   input=data, timeout=30)


def exercise(args, tmp):
    client = tmp / "client"
    loader = os.environ.get("LD_LIBRARY_PATH", "")
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-O2",
                    f"-I{args.prefix}/include", Path(__file__).with_suffix(".c"), f"-L{args.prefix}/lib",
                    "-lheif", "-ldl", f"-Wl,-rpath-link,{args.prefix}/lib:{loader}", "-o", client], check=True)
    libraries = {"original": args.original.resolve(strict=True), "rust": args.rust.resolve(strict=True)}
    for name, lib in libraries.items():
        (tmp / name).mkdir()
        (tmp / name / "libheif.so.1").symlink_to(lib)

    def run(name, mode):
        sink = tmp / "dump"
        env = dict(os.environ, LD_LIBRARY_PATH=f"{tmp / name}:{loader}")
        status = subprocess.check_output([client, libraries[name], layout, mode, path, sink],
                                         text=True, env=env, timeout=30).strip()
        return status, sink.read_bytes()

    rows = []
    for codec, layout in [("hevc", "still"), ("hevc", "sequence"), ("avc", "sequence"), ("vvc", "sequence")]:
        path = tmp / ("frame.heic" if layout == "still" else "test.mp4")
        n, end = (1, "0/0") if layout == "still" else (3, "13/0")
        reference, pixels = None, None
        cases = [[width]*n for width in (4, 1, 2)]
        if n == 3:
            cases.append([1, 2, 4])
        for widths in cases:
            tag = f"{layout}/{codec}/{widths}"
            path.write_bytes(still(*sample(codec, widths[0])) if n == 1 else movie(codec, widths))
            orig, op = run("original", "plugin")
            rust, rp = run("rust", "plugin")
            require(rust == f"{n},{n},{end}", f"{tag} decoder: {rust}")
            if widths[0] == 4:
                reference = rp
            require(rp == reference and len(list(packets(rp))) == n, f"{tag} changed ABI packet")
            if codec == "vvc":
                require(orig == "0,0,4/0", f"{tag} upstream VVC: {orig}")
                result = "headers-only"
            elif widths[0] == 4:
                require((orig, op) == (rust, rp), f"{tag} upstream packet: {orig}")
                result = "exact"
            else:
                require(orig == "0,0,2/0" and not op, f"{tag} upstream short prefix: {orig}")
                result = "normalized"
            if n == 3:
                expected = [sample(codec, width)[1] for width in widths]
                for reader in libraries:
                    if codec == "vvc" and reader == "original":
                        continue
                    status, data = run(reader, "raw")
                    require(status == f"0,{n},{end}" and list(packets(data)) == expected,
                            f"{tag} {reader} raw: {status}")
            if codec != "vvc":
                # Decode the exact packets captured from the plugin as Annex B.
                raw = "h264" if codec == "avc" else "hevc"
                decoded = ffmpeg(["-f", raw, "-i", "-"], annex_b(rp))
                if pixels is None:
                    pixels = decoded
                require(len(decoded) == n*4096 and decoded == pixels, f"{tag} FFmpeg packet luma")
                if n == 3:
                    require(ffmpeg(["-i", path]) == pixels, f"{tag} FFmpeg container luma")
            if codec == "hevc":
                expected = (f"{n},0,{end}", pixels)
                require(run("rust", "native") == expected, f"{tag} native luma")
                upstream = expected if widths[0] == 4 else ("0,0,2/0", b"")
                require(run("original", "native") == upstream, f"{tag} upstream native")
            rows.append([layout, codec, "-".join(map(str, widths)), result, orig, rust,
                         sha256(rp).hexdigest(), sha256(pixels).hexdigest() if pixels else ""])
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("prefix", "original", "rust", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    with TemporaryDirectory() as directory:
        rows = exercise(args, Path(directory))
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="") as dst:
        writer = csv.writer(dst, lineterminator="\n")
        writer.writerow("layout codec widths result original rust plugin_sha256 ffmpeg_y_sha256".split())
        writer.writerows(rows)
    print(f"NAL framing: {len(rows)} cases, {sum(bool(row[-1]) for row in rows)} FFmpeg luma checks")


if __name__ == "__main__":
    main()
