# SPDX-License-Identifier: LGPL-3.0-or-later
"""Use the native VVC oracle client with either builtins or loaded modules."""
from hashlib import sha256
import os
import platform
from pathlib import Path
import subprocess
import sys
from struct import pack_into, unpack_from

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "benchmarks/sequence"))
from j2k import source, unpack  # noqa: E402
from panels import check, save  # noqa: E402

WORK = Path(os.environ["P24_VVC_WORK"])
LIBS = {"original": Path(os.environ["P24_VVC_ROOT"]), "rust": WORK / "rust"}


def call(side, *args, reject=False, alternate=None):
    env = dict(os.environ, P24_EXPECT_LIBRARY=str(LIBS[side] / "libheif.so.1"),
               LD_BIND_NOW="1", LD_LIBRARY_PATH=f"{LIBS[side]}:{os.environ['LD_LIBRARY_PATH']}")
    if alternate:
        env["LD_LIBRARY_PATH"] = f"{alternate}:{env['LD_LIBRARY_PATH']}"
    env.pop("P24_MODULES", None)
    if side == "rust":
        env["P24_MODULES"] = "1"
    done = subprocess.run(["./client", *map(str, args)], env=env, capture_output=True,
                          cwd=WORK, timeout=150)
    check(done.returncode == int(reject), side, args, done.returncode, done.stderr[-480:])
    return done.stderr.decode().split(" ", 1)[0] if reject else done.stdout.decode()


def worker(*args):
    cmd = subprocess.run(["./worker", *map(str, args)], cwd=WORK, capture_output=True, timeout=180)
    check(cmd.returncode == 0, args, cmd.stderr[-350:])


def cases():
    for encoder, depths in [("vvenc", [10]), ("uvg266", [8]), ("vvenc", [8])]:
        for depth in depths:
            for chroma in (0, 1):
                for kind in ("still", "movie"):
                    yield encoder, kind, 128, 128, chroma, depth


def prefix_checks():
    (WORK / "raw").write_bytes(bytes([128]) * (128 * 128 * 3 // 2))
    worker("encode", "still", "vvenc", 128, 128, 1, 8, 70, "flat")
    rows = []
    for decoder in ("vvdec", "ffmpeg"):
        call("original", "decode", "still", decoder, "flat", "base")
        ref = (WORK / "base").read_bytes()
        check(len(ref) == 20 + 128 * 128 * 3 // 2, decoder)
        for kind in ("still", "movie"):
            for size in (1, 2, 4):
                worker("reframe", "flat", size, "prefixed", kind)
                args = ("decode", kind, decoder, "prefixed", "out")
                original = call("original", *args, reject=size != 4) or "0/0"
                check(original == ("0/0" if size == 4 else "2/0"), args, original)
                if size == 4:
                    check((WORK / "out").read_bytes()[20:] == ref[20:], args)
                call("rust", *args)
                value = (WORK / "out").read_bytes()
                check(value[20:] == ref[20:] and value[:16] == ref[:16], kind, size, decoder)
                rows.append((kind, size, decoder, original, "0/0", "exact"))
        # Exercise errors in still configuration, sample layout and dimensions
        # independently. Do not hand corrupted access units to the backends.
        data = (WORK / "flat").read_bytes()
        for note in ("size", "length", "header", "inter"):
            bad = bytearray(data)
            if note == "size":
                pack_into(">I", bad, bad.index(b"ispe") + 8, 127)
            elif note == "header":
                bad[bad.index(b"vvcC") + 8] &= 7
            elif note == "length":
                pack_into(">I", bad, bad.index(b"mdat") + 4, 0x7fffffff)
            else:
                pos = bad.index(b"mdat") + 4
                while pos < len(data):
                    n = unpack_from(">I", bad, pos)[0]
                    check(2 < n <= len(data) - pos - 4)
                    if bad[pos+5] >> 3 in (7, 8, 9):
                        bad[pos+5] &= 7
                        break
                    pos += n + 4
                check(pos < len(data))
            (WORK / "bad").write_bytes(bad)
            status = call("rust", "decode", "still", decoder, "bad", "out", reject=True)
            check(status == {"size": "2/129", "length": "2/100", "header": "2/0",
                             "inter": "2/0"}[note], decoder, note, status)
            check(not (WORK / "out").read_bytes(), note)
            rows.append(("still", note, decoder, "skip", status, "rejected"))
    save("vvc-framing", "kind prefix_or_case decoder original rust plane_check", rows)


def switches():
    rows = []
    for name, encoder, w, b, gop in (("first", "vvenc", 128, 8, "p"),
                                    ("second", "uvg266", 192, 8, "intra"),
                                    ("third", "vvenc", 192, 10, "intra")):
        (WORK / "raw").write_bytes(b"".join(source(w, 128, 1, b, i) for i in range(4)))
        worker("encode", "movie", encoder, w, 128, 1, b, 70, name, "100,250,400,33", 2, gop, 0)
        if name == "first":
            continue
        worker("join", "first", name, "joined")
        for decoder in ("ffmpeg", "vvdec"):
            def read(lib, file):
                call(lib, "decode", "movie", decoder, file, "out")
                return (WORK / "out").read_bytes()

            def loop(file, width, bits):
                result = read("original", file)
                size = (20 + width * 128 * 3 // 2 * (1 if bits == 8 else 2)) * 4
                check(len(result) == 2 * size and result[:size] == result[size:], name)
                return result[:size]

            first, middle = loop("first", 128, 8), loop(name, w, b)
            expected = (first + middle + first) * 2
            for lib in LIBS:
                check(read(lib, "joined") == expected, name, decoder, lib)
            rows.append((decoder, encoder, w, b, 24, "exact"))
    save("vvc-switch", "decoder middle_encoder middle_width middle_depth frames comparison", rows)


def vvdec_control():
    if platform.machine() != "aarch64" or "VVC_PREVIEW" not in os.environ:
        return None
    # The same ABI and SIMD, built with GCC -fno-strict-aliasing.
    sys.path.insert(0, str(ROOT / "tools/compatibility"))
    from vvc_dispatch import linked
    alt = Path(os.environ["VVC_PREVIEW"]) / "deps/aliasing/3.3.0/lib"
    for file in (LIBS["original"] / "libheif.so.1", WORK / "decoder_vvdec.so"):
        env = dict(os.environ, LD_LIBRARY_PATH=f"{alt}:{LIBS['original']}:{os.environ['LD_LIBRARY_PATH']}")
        check(linked(file, env, "libvvdec.so.3").samefile(alt / "libvvdec.so.3"), "missing VVdeC control")
    return alt


def decode(kind, decoder, name, threads, geometry, alternate=None):
    results = []
    for reader in LIBS:
        call(reader, "decode", kind, decoder, name, reader + ".raw", threads, alternate=alternate)
        data = (WORK / (reader + ".raw")).read_bytes()
        results.append(unpack(data, *geometry, kind))
    check(results[0] == results[1], name, decoder, threads, alternate)
    return sha256(results[0]).hexdigest()


def main():
    replay = os.environ.get("P24_VVC_REPLAY")
    capture = os.environ.get("P24_VVC_CAPTURE")
    check(not (capture and replay), "choose capture or replay")
    if capture:
        Path(capture).mkdir(parents=True, exist_ok=True)
    alt = vvdec_control()
    hashes = []
    for lib in LIBS:
        lines = call(lib).splitlines()
        check(lines[0] == "libheif 1.23.7", lines)
        check({line.split()[1] for line in lines[1:] if line.startswith("vvc ")}
              >= {"vvdec", "ffmpeg", "uvg266", "vvenc"}, lines)
    prefix_checks()
    switches()
    rows = []
    rejects = []
    for encoder, kind, w, h, c, b in cases():
        print(encoder, kind, w, h, c, b, flush=True)
        raw = [source(w, h, c, b, i) for i in range(3 if kind == "movie" else 1)]
        (WORK / "raw").write_bytes(b"".join(raw))
        extra = ["100,250,400", 2, "intra", 0] if kind == "movie" else []
        args = ("encode", kind, encoder, w, h, c, b, "70")
        if b == 10:
            # VVenC itself accepts 10-bit input, but the pinned C plugin
            # explicitly restricts its input to eight bits.
            statuses = [call(side, *args, "unused", *extra, reject=True) for side in LIBS]
            check(statuses == ["8/3001", "8/3001"], statuses)
            rejects.append((encoder, kind, c, b, *statuses))
        for writer in (["native"] if b == 10 else LIBS):
            name = writer + ".heif"
            case = f"{encoder}-{kind}-{c}-{b}-{writer}.heif"
            if replay:
                (WORK / name).write_bytes((Path(replay) / case).read_bytes())
            elif writer == "native":
                worker(*args, name, *extra)
            else:
                call(writer, *args, name, *extra)
            data = (WORK / name).read_bytes()
            check(b"vvc1" in data and b"vvcC" in data, writer, encoder)
            if capture:
                (Path(capture) / case).write_bytes(data)
            geometry = (len(raw[0]), w, h, c, b)
            base = {}
            for decoder in ("vvdec", "ffmpeg"):
                for threads in (1, 3):
                    digest = decode(kind, decoder, name, threads, geometry)
                    check(base.setdefault(decoder, digest) == digest, case, "thread-dependent output")
                    rows.append((encoder, kind, w, h, c, b, writer, decoder, threads,
                                 6 if extra else 1, digest, "exact"))
            control = "-"
            if alt:
                control = decode(kind, "vvdec", name, 1, geometry, alt)
                check(control == base["ffmpeg"], case, "VVdeC control differs from FFmpeg")
            if platform.machine() == "x86_64":
                check(base["vvdec"] == base["ffmpeg"], case, "VVdeC differs from FFmpeg")
            hashes.append((case, len(data), sha256(data).hexdigest(), base["vvdec"], base["ffmpeg"], control))
    save("vvc-inputs", "case bytes file_sha256 vvdec ffmpeg no_alias", hashes)
    check(len(rows) == 80 and len(rejects) == 4)
    save("vvc-depth", "encoder kind chroma bits original rust", rejects)
    save("vvc", "encoder kind width height chroma depth writer decoder threads frames sha256 rust", rows)


if __name__ == "__main__":
    main()
