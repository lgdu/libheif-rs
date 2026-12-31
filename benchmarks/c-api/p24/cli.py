# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run the same upstream tools, arguments and input bytes against two libraries."""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import re
import shlex
import shutil
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from package_cli import ROOT, png
from panels import check, save


def scenarios(entries):
    for tool, flag in entries:
        if flag in ("-h", "--help", "-v", "--version"):
            yield tool, flag[1:].replace("-", "long-"), flag
    enc = "heif-enc"
    dec = "heif-dec"
    view = "heif-view"
    info = "heif-info"
    test = "heif-test"
    thumb = "heif-thumbnailer"
    bayer = "heif-gen-bayer"
    for tool, flag in ((enc, "--list-encoders"), (dec, "--list-decoders"), (view, "--list-decoders")):
        yield tool, "available", flag
    yield enc, "parameters", "--avif --encoder aom --params"
    yield enc, "parameters-short", "-e x265 -P"
    yield enc, "hevc", "--hevc --quality 73 --thumb 48 --no-thumb-alpha --no-alpha --output out.heic alpha.png"
    yield enc, "av1", "-A -q 73 -t 48 -e aom -p speed=6 -o out.avif input.png"
    yield enc, "alpha", "--premultiplied-alpha --lossless -o out.avif alpha.png"
    yield enc, "lossless", "-L -C nn -o out.avif input.png"
    yield enc, "depth", "--bit-depth 10 --chroma-downsampling average -o out.avif wide.png"
    yield enc, "wide", "-b 12 --color-profile 709 -o out.avif wide.png"
    yield enc, "colr", ("--matrix_coefficients 6 --colour_primaries 1 --transfer_characteristic 13 "
                        "--full_range_flag 1 --enable-two-colr-boxes --clli 1000,400 --pasp 4,3 -o out.avif input.png")
    yield enc, "rotation", "--rotate-cw 90 --flip-h --pitm-description caption -o out.avif input.png"
    yield enc, "mirror", "--flip-v --add-compatible-brand test --unif -o out.heic input.png"
    yield enc, "plugins", "--verbose --plugin-directory empty --avif -o out.avif input.png"
    yield enc, "timing", "--benchmark -o out.avif input.png"
    yield enc, "projection", "--omaf-image-projection equirectangular -o out.avif input.png"
    yield enc, "compact", "--mini -o out.avif input.png"
    yield enc, "grid", "--cut-tiles 64 --tiling-method grid -o out.avif square.png"
    yield enc, "tiles", ("--tiled-input --tiled-image-width 184 --tiled-image-height 120 "
                         "--tiled-input-x-y -o out.avif tile-0-0.png")
    yield enc, "tiles-yx", "-T -o out.avif tile-0-0.png"
    yield enc, "pyramid", "--add-pyramid-group -o out.avif small.png input.png"
    yield enc, "uncompressed", "--uncompressed --unci-compression-method none --component-content-ids -o out.heif input.png"
    yield enc, "raw", "-U --raw --raw-width 64 --raw-height 64 --raw-type uint16 --raw-endian big -o out.heif plane.bin"
    yield enc, "mime", ("--add-mime-item text/plain --mime-item-name caption --mime-item-file item.txt "
                        "--turtle item.ttl --embed-turtle --enable-metadata-compression deflate -o out.avif input.png")
    yield enc, "clock", ("--sequence --timebase 1000 --duration 40 --repetitions 2 --max-frames 2 "
                         "--gop-structure intra-only --set-gimi-track-id camera --sai-data-file frames.sai "
                         "--omaf-image-projection equirectangular -o out.avif f1.png")
    yield enc, "video", ("-S -V --fps 25 --gop-structure low-delay --min-keyframe-distance 1 "
                         "--max-keyframe-distance 2 -o out.avif f1.png")
    yield enc, "metadata", ("-S --video --fps 25 --vmt-metadata binary.vmt --binary-metadata-track "
                            "--metadata-track-uri urn:sample -o out.avif f1.png")
    for codec in ("vvc", "avc", "jpeg", "jpeg2000", "htj2k"):
        yield enc, "backend-" + codec, f"--{codec} -o out.heif input.png"
    yield dec, "strict", ("--strict --decoder dav1d --codec-threads 1 --tile-threads 2 "
                          "--png-compression-level 4 --quiet --output out.png base.avif")
    yield dec, "jpeg", "--quality 82 --chroma-upsampling bilinear --auto-correct base.heic out.jpg"
    yield dec, "short", "-s -q 85 -d libde265 -C nn -o out.jpg base.heic"
    yield dec, "attachments", "--with-xmp --with-exif --skip-exif-offset meta.avif out.png"
    yield dec, "aux", "--with-aux --no-colons mixed.avif out.png"
    yield dec, "alpha", "--transparency-composition-mode checkerboard alpha.avif out.jpg"
    yield dec, "grid", "--tiles --disable-limits grid.avif out.png"
    yield dec, "animation", "--sequence --ignore-editlist video.avif frame.png"
    yield dec, "frames", "-S video.avif frame.png"
    yield dec, "mime", "--extract-mime-item text/plain mime.avif out.png"
    yield info, "boxes", "--dump-boxes --disable-limits mixed.avif"
    yield info, "grid", "-d grid.avif"
    yield test, "raw", "--decode-img 1 base.heic"
    yield test, "raw-av1", "-d 1 base.avif"
    yield test, "metadata", "--metadata 1:2 meta.avif"
    yield test, "metadata-xmp", "-m 1:3 meta.avif"
    yield thumb, "primary", "-p -s 32 mixed.avif out.png"
    yield thumb, "stored", "-s 48 mixed.avif out.png"
    yield bayer, "sensor", "--bit-depth 12 --pattern rgbw wide.png out.heif"
    yield bayer, "cfa", "-b 8 -p BGGR input.png out.heif"
    yield bayer, "animation", "--sequence --video --fps 25 f1.png out.heif"
    yield bayer, "video", "-S -V f1.png out.heif"
    for depth in range(8, 17):
        yield bayer, f"rgbw-{depth}", f"-b {depth} --pattern rgbw wide.png out.heif"
        yield bayer, f"pict-{depth}", f"-S -b {depth} --fps 24 -p rgbw w1.png out.heif"
    yield view, "timing", ("--decoder dav1d --speedup 5 --show-sai --show-frame-duration --show-track-metadata "
                           "--ignore-editlist clock.avif")
    yield view, "metadata", "-d dav1d --show-metadata-text --show-metadata-hex video.avif"
    yield view, "all", "--show-all video.avif"
    yield "heif-convert", "alias", "--strict base.avif out.png"
    for command, args in (
        (enc, "--quality 80 -o out.avif absent.png"), (dec, "--strict absent.avif out.png"),
        (thumb, "-s 32 absent.heic out.png"), (info, "--dump-boxes absent.heic"),
        (test, "-m 1:2 absent.heic"), (bayer, "-b 12 -p rgbw absent.png out.heif"),
        (view, "--show-all absent.avif"),
    ):
        yield command, "missing", args
    yield dec, "write-error", "--strict base.avif missing/out.png"
    yield enc, "write-error", "--avif -q 60 -o missing/out.avif input.png"
    yield dec, "bad-mode", "--transparency-composition-mode nope alpha.avif out.png"
    yield enc, "bad-color", "--chroma-downsampling nope -o out.avif input.png"
    yield bayer, "bad-cfa", "--pattern xyz input.png out.heif"
    yield view, "bad-speed", "--speedup 0 video.avif"


def chart(w, h, alpha):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))
    raw = bytearray()
    for y in range(h):
        raw.append(0)
        for x in range(w):
            raw.extend((x * 3 % 256, y * 7 % 256, (x + y) * 5 % 256))
            if alpha:
                raw.append((x + 3*y) % 256)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6 if alpha else 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def setup(work):
    (work / "empty").mkdir()
    for name, data in [("input", png(8)), ("wide", png(16)), ("small", chart(48,32,False)),
                       ("alpha", chart(96,64,True)), ("square", chart(128,128,False))]:
        (work / f"{name}.png").write_bytes(data)
    for i in range(4):
        (work / f"tile-{i//2}-{i%2}.png").write_bytes(png(8, 17*i))
        if i:
            (work / f"f{i}.png").write_bytes(png(8, i))
            (work / f"w{i}.png").write_bytes(png(16, i))
    (work / "plane.bin").write_bytes(b"".join(struct.pack(">H", (i * 17) % 65536) for i in range(4096)))
    (work / "item.txt").write_text("metadata from HEIF\n")
    (work / "item.ttl").write_text("<urn:photo> <urn:ref> <urn:test> .\n")
    (work / "binary.vmt").write_text("WEBVMT\n\n00:00:00.000 --> 00:00:00.040\n01020304\n\n"
                                     "00:00:00.040 --> 00:00:00.080\n05060708\n\n")
    (work / "frames.sai").write_text("suid\n---\nfirst\nsecond\nthird\n")


def env_for(provider):
    return dict(os.environ, LC_ALL="C", SDL_VIDEODRIVER="dummy", SDL_RENDER_DRIVER="software",
                LD_BIND_NOW="1", LIBHEIF_PLUGIN_PATH="empty", OMP_NUM_THREADS="1",
                LD_LIBRARY_PATH=str(provider) + os.pathsep + os.environ.get("LD_LIBRARY_PATH", ""))


def execute(directory, env, *args):
    proc = subprocess.run(args, cwd=directory, env=env, capture_output=True, timeout=30)
    check(proc.returncode >= 0, args, proc.returncode, proc.stderr[-300:])
    return proc.returncode, proc.stdout, proc.stderr


def digest(data):
    return sha256(data).hexdigest()


def expected(tool, case, words):
    if case.startswith("backend-") or case in {"bad-color", "bad-mode", "bad-speed"}:
        return 5, 0
    if case == "missing":
        return {"heif-test": 0, "heif-dec": 10, "heif-info": 10, "heif-view": 10}.get(tool, 1), 0
    if case == "write-error":
        return (5 if tool == "heif-enc" else 0), 0
    if case == "bad-cfa" or (tool == "heif-thumbnailer" and case == "h"):
        return 1, 0
    if tool == "heif-dec" and ("out." in words or "frame.png" in words):
        return 0, {"grid": 4, "aux": 4, "attachments": 3, "frames": 3, "animation": 3, "mime": 2}.get(case, 1)
    return 0, int("out." in words)


def stable_output(data, case):
    if case != "uncompressed":
        return data
    # --component-content-ids generates a distinct random UUID for each RGB
    # component. Verify their number, uniqueness, version and variant first.
    pattern = rb"urn:uuid:[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}(?=\0)"
    ids = re.findall(pattern, data)
    check(data.count(b"urn:uuid:") == len(ids) == len(set(ids)) == 3, case, "invalid component ids")
    numbers = iter(range(1, 4))
    return re.sub(pattern, lambda _: f"urn:uuid:00000000-0000-4000-8000-{next(numbers):012x}".encode(), data)


def file_hash(files, case=None):
    parts = [f"{k} {digest(stable_output(data, case))}\n" for k, data in sorted(files.items())]
    return digest("".join(parts).encode()) if parts else "-"


def streams(data, path, case):
    # Compare both providers first, including the actual working directory.
    # Redact only temporary names in the anonymous, reproducible report.
    data = data.replace(os.fsencode(path), b"<work>")
    if case == "timing":
        data = re.sub(rb"(PSNR: [^ ]+ time: )[\d.]+", rb"\g<1><seconds>", data)
    return data


def run_command(args, envs, root, source, tool, case, words):
    path = root / f"{tool}-{case}"
    context = (tool, case)
    providers = (args.original, args.rust)
    outcomes = []
    frames = []
    for env in envs:
        shutil.copytree(source, path)
        code, stdout, stderr = execute(path, env, args.tools / tool, *shlex.split(words))
        outputs = {p.name: p.read_bytes() for p in path.iterdir() if not (source / p.name).exists()}
        check((code, len(outputs)) == expected(tool, case, words) and all(outputs.values()),
              context, code, list(outputs), stderr[-512:])
        if case in ("missing", "write-error") or code:
            check(stderr, context, code)
        if tool == "heif-enc" and case == "timing":
            check(re.search(rb"PSNR: [^ ]+ time: [\d.]+ size: -?\d+", stdout), context, stdout)
            stdout = streams(stdout, path, case)
        outcomes.append((code, stdout, stderr, outputs))
        if tool in ("heif-enc", "heif-gen-bayer") and outputs:
            for reader, provider in zip(envs, providers):
                rc, raw, err = execute(path, reader, args.reopen, provider / "libheif.so.1", next(iter(outputs)))
                check(not rc and raw and b"component " in raw, context, provider, rc, err[-512:])
                if case == "clock":
                    check(b"1000 2 camera\n" in raw and b" first\n" in raw and b" second\n" in raw, context)
                if case == "metadata":
                    check(b" urn:sample\ndata 40 01020304\ndata 1 05060708\n" in raw, context)
                if case.startswith("pict-"):
                    check(b"track 70696374 24\n" in raw and raw.count(b"pattern 4 4 ") == 3, context)
                if case == "projection":
                    check(not raw.startswith(b"projection 255\n"), context)
                frames.append(raw)
        shutil.rmtree(path)
    (code, out, err, a), (_, out2, err2, b) = outcomes
    check(out == out2 and err == err2, context, out[:200], out2[:200], err[-256:], err2[-256:])
    check(a.keys() == b.keys(), context, a.keys(), b.keys())
    if frames:
        check(len(frames) == 4 and len(set(frames)) == 1, context, list(map(digest, frames)))
    if a != b:
        allowed = case in ("projection", "compact", "clock", "video", "metadata", "uncompressed", "raw")
        check(frames and (tool == "heif-gen-bayer" or allowed), context, list(a), file_hash(a), file_hash(b))
    return (tool, case, words, code, digest(streams(out, path, case)), digest(streams(err, path, case)),
            len(a), sum(map(len, a.values())), sum(map(len, b.values())), file_hash(a, case), file_hash(b, case),
            len(frames), digest(frames[0]) if frames else "-", "exact" if a == b else "container")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("tools", "original", "rust", "author", "reopen"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    with (ROOT / "docs/compatibility/cli.csv").open() as f:
        entries = [(r[1], r[2]) for r in list(csv.reader(f))[1:]]
    tests = list(scenarios(entries))
    opts = set(entries)
    check(len(opts) == 168)
    pairs = [(tool, flag) for tool, _, words in tests for flag in shlex.split(words)
             if flag.startswith("-") and tool != "heif-convert"]
    check(set(pairs) == opts, sorted(opts-set(pairs)), sorted(set(pairs)-opts))
    envs = [env_for(lib) for lib in (args.original, args.rust)]
    with TemporaryDirectory() as temp:
        root = Path(temp)
        source = root / "source"
        source.mkdir()
        setup(source)
        for tool in {t for t, _, _ in tests}:
            for provider, env in zip((args.original, args.rust), envs):
                linked = execute(source, env, "ldd", args.tools / tool)[1].decode().splitlines()
                path = next(row for row in linked if "libheif.so.1 =>" in row)
                check(Path(path.split(" => ")[1].split(" (")[0]).samefile(provider / "libheif.so.1"), path)
        for case, dest in (("metadata", "meta.avif"), ("mixed", "mixed.avif")):
            code, _, err = execute(source, envs[0], args.author, args.original / "libheif.so.1", "avif", case, dest)
            check(code == 0, case, err)
        for spec, dst in (("input.png", "base.avif"), ("input.png", "base.heic"), ("alpha.png", "alpha.avif"),
                          ("--cut-tiles 64 square.png", "grid.avif"), ("--add-mime-item text/plain "
                           "--mime-item-file item.txt input.png", "mime.avif"),
                          ("-S --fps 25 --max-frames 2 --gop-structure intra-only --sai-data-file frames.sai "
                           "f1.png", "clock.avif"),
                          ("-S --fps 25 --metadata-track-uri urn:sample --binary-metadata-track "
                           "--vmt-metadata binary.vmt f1.png", "video.avif")):
            code, _, err = execute(source, envs[0], args.tools / "heif-enc", "-o", dst, *shlex.split(spec))
            check(not code and (source / dst).stat().st_size, spec, err[-450:])
        rows = [run_command(args, envs, root, source, *test) for test in tests]
    save("cli", "tool case arguments exit stdout_sha256 stderr_sha256 files original_bytes rust_bytes "
         "original_sha256 rust_sha256 reopens decoded_sha256 comparison", rows)


if __name__ == "__main__":
    main()
