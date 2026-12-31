# SPDX-License-Identifier: LGPL-3.0-or-later
"""Physical packets, absolute fragment bases and timed device metadata."""

from fractions import Fraction
from hashlib import sha256
from pathlib import Path
from struct import pack, unpack_from
import subprocess
import os
from contextlib import chdir

from compare import capture, ffprobe, inputs, write


def boxes(data):
    start = 0
    while start < len(data):
        size, tag = unpack_from(">I4s", data, start)
        assert 8 <= size <= len(data) - start
        yield tag, start, data[start + 8 : start + size]
        start += size


def child(data, kind):
    (item,) = (payload for tag, _, payload in boxes(data) if tag == kind)
    return item


def box(tag, body):
    return pack(">I4s", 8 + len(body), tag) + body


def words(*values):
    return pack(">" + "I" * len(values), *values)


def tables(data):
    # Independent parsing of the external FFmpeg muxer's 64-bit bases,
    # default durations and overrides. This control never uses ffprobe
    # duration to derive the expected sample delta.
    clocks = {}
    counts = [0, 0]
    seen = 0
    for kind, offset, moof in boxes(data):
        if kind != b"moof":
            continue
        seen += 1
        for k, _, traf in boxes(moof):
            if k != b"traf":
                continue
            flags, track, base, delta = unpack_from(">IIQI", child(traf, b"tfhd"))
            assert flags == 0x39 and base == offset
            run = child(traf, b"trun")
            fields, n = unpack_from(">II", run)
            first = 8 + 4 * (fields & 5).bit_count()
            stride = 4 * (fields >> 8).bit_count()
            assert len(run) == first + stride * n
            override = bool(fields & 256)
            counts[override] += n
            clocks.setdefault(track, []).extend(
                unpack_from(">I", run, first + i * stride)[0] if override else delta for i in range(n)
            )
    assert seen >= 3 and min(counts) > 0
    return clocks, seen, counts


def descriptor_hashes(data):
    # ffprobe enumerates fdsc but emits no packets for a zero stts delta.
    # Walk its independent fixed stsc map and check every original byte.
    moov = child(data, b"moov")
    for tag, _, track in boxes(moov):
        if tag != b"trak":
            continue
        table = child(child(child(track, b"mdia"), b"minf"), b"stbl")
        entry = child(table, b"stsd")
        if entry[12:16] != b"fdsc":
            continue
        assert child(table, b"stsc") == words(0, 1, 1, 1, 1)
        sizes = child(table, b"stsz")
        offsets = child(table, b"stco")
        flags, fixed, n = unpack_from(">III", sizes)
        assert flags == fixed == 0 and child(table, b"stts") == words(0, 1, n, 0)
        assert offsets[:8] == words(0, n)
        for i in range(n):
            at = unpack_from(">I", offsets, 8 + i * 4)[0]
            length = unpack_from(">I", sizes, 12 + i * 4)[0]
            assert 0 < length <= len(data) - at
            yield sha256(data[at : at + length]).hexdigest()


def attach(data):
    # Use original GPMF bytes, descriptions and durations. Test-only
    # roll/prol runs and auxiliary records are synthetic and interleaved.
    output = bytearray()
    groups = 0
    runs = 0
    total = 0
    for tag, pos, part in boxes(data):
        if tag == b"mdat":
            continue
        if tag != b"moof":
            output.extend(box(tag, part))
            continue
        traf = child(part, b"traf")
        table = child(traf, b"trun")
        flags, n, offset = unpack_from(">III", table)
        assert flags == 0x701
        start = pos + offset
        assert 1 <= n <= 3
        raw = []
        extra = []
        for j in range(n):
            length = unpack_from(">I", table, 16 + 12 * j)[0]
            raw.append(data[start : start + length])
            start += length
            extra.append(b"" if (total + j) % 3 == 1 else bytes((total + j, 7)))
        aux = box(b"saiz", words(1) + b"test" + words(3) + b"\0" + words(n) + bytes(map(len, extra)))
        for name, distance in [(b"roll", -1), (b"prol", -2)]:
            aux += box(b"sgpd", words(1 << 24) + name + words(2, 2) + pack(">hh", distance, 0))
            ids = [0x10001 if j == 0 and groups else 0x10002 if j == 2 else 0 for j in range(n)]
            aux += box(b"sbgp", words(0) + name + words(n) + b"".join(words(1, x) for x in ids))

        def build(base):
            body = box(b"tfhd", child(traf, b"tfhd")) + box(b"tfdt", child(traf, b"tfdt"))
            payload = b""
            positions = []
            for i, j in [(0, 1), (1, n)]:
                if i == j:
                    continue
                body += box(
                    b"trun", words(flags, j - i, base + len(payload)) + table[12 + 12 * i : 12 + 12 * j]
                )
                payload += b"".join(raw[i:j])
                positions.append(base + len(payload))
                payload += b"".join(extra[i:j])
            wide = groups % 2
            addresses = b"".join(pack(">Q" if wide else ">I", x) for x in positions)
            index = box(b"saio", words(1 | wide << 24) + b"test" + words(3, len(positions)) + addresses)
            return box(
                b"moof", box(b"mfhd", child(part, b"mfhd")) + box(b"traf", body + aux + index)
            ), box(b"mdat", payload)

        moof, mdat = build(len(build(0)[0]) + 8)
        output.extend(moof + mdat)
        total += n
        groups += 1
        runs += min(2, n)
    return output, groups, runs


def raw(args, side, path, index, expected):
    lib = args.reference if side == "upstream" else args.rust
    records, _, status = capture([args.run / "raw", lib / "libheif.so.1", path, str(index)], lib)
    if status == "end 13/0":
        assert [(r[5], r[-1]) for r in records] == [(r[5], r[-1]) for r in expected], (
            path,
            index,
            side,
            len(records),
            len(expected),
        )
        return "exact"
    assert not records
    return status


def external(args, path, sensor):
    if sensor:
        file = path
        mode = "sensor"
    else:
        file = args.run / ("external-" + path.name)
        subprocess.run(
            [
                "ffmpeg",
                "-v",
                "error",
                "-y",
                "-i",
                path,
                "-map",
                "0",
                "-c",
                "copy",
                "-movflags",
                "+empty_moov+skip_trailer",
                "-frag_duration",
                "560000",
                "-f",
                "mp4",
                file,
            ],
            check=True,
            timeout=60,
        )
        mode = "movie"
        clocks, groups, counts = tables(file.read_bytes())
    packets, _, summary = capture([args.run / "physical", file, mode])
    streams, observed = ffprobe(file)
    rows = []
    for i, track in enumerate(streams):
        expected = [p for p in packets if p[0] == i]
        actual = observed[i]
        assert expected and Fraction(track["time_base"]) == Fraction(1, expected[0][1])
        duration = missing = different = 0
        if sensor and i == 4:
            assert not actual
            assert list(descriptor_hashes(file.read_bytes())) == [p[-1] for p in expected]
            assert all(p[5] == 0 for p in expected)
        else:
            assert len(expected) == len(actual)
            base = actual[0]["dts"]
            origin = min(p["pts"] for p in actual)
            for j, (got, want) in enumerate(zip(actual, expected, strict=True)):
                assert got["data_hash"].split(":")[1] == want[-1]
                assert (got["dts"] - base, got["pts"] - origin, int("K" in got["flags"])) == (
                    want[3],
                    want[4],
                    want[7],
                )
                if j + 1 < len(actual):
                    assert actual[j + 1]["dts"] - got["dts"] == want[5]
                if "duration" not in got:
                    missing += 1
                elif got["duration"] != want[5]:
                    different += 1
                else:
                    duration += 1
        if not sensor:
            assert clocks[i + 1] == [p[5] for p in expected]
            assert not different or (
                track.get("codec_name") == "aac"
                and different <= 2
                and all(
                    a.get("duration", b[5]) == b[5]
                    for a, b in zip(actual[1:-1], expected[1:-1], strict=True)
                )
            )
        else:
            assert different == 0
        a = b = ""
        if sensor and i in (3, 4) or not sensor and i == 0:
            a = raw(args, "upstream", file, i + 1, expected)
            b = raw(args, "rust", file, i + 1, expected)
            assert a == ("exact" if sensor else "read 2/0") and b == "exact", (a, b)
        rows.append(
            dict(
                case=path.stem,
                track=i + 1,
                format=track.get("codec_name", "unknown"),
                packets=len(expected),
                timescale=expected[0][1],
                ffprobe=len(actual),
                bytes_dts_pts_sync=len(actual),
                duration=duration,
                missing=missing,
                different=different,
                direct_table=len(expected) if not sensor or i == 4 else 0,
                libheif=a,
                rust=b,
            )
        )
    if not sensor:
        _, total, restarted, peak, init, offset, end = summary.split()
        assert int(total) == len(packets) and int(init) < int(offset) < int(end)
        return rows, dict(
            case=path.stem,
            fragments=groups,
            packets=total,
            restarted=restarted,
            tfhd=counts[0],
            trun=counts[1],
            window=peak,
            init=init,
            offset=offset,
            end=end,
        )
    _, scale, movie, track, count = summary.split()
    data, ngroup, runs = attach(Path("gpmd.mp4").read_bytes())
    device = args.run / "attached.mp4"
    device.write_bytes(data)
    result, _, status = capture([args.run / "physical", device, "verify"])
    original = [p for p in packets if p[0] == 3]
    assert len(result) == len(original) == int(count)
    assert [p[1:] for p in original] == [p[1:] for p in result]
    a = raw(args, "upstream", device, 1, result)
    b = raw(args, "rust", device, 1, result)
    assert a == "read 2/0" and b == "exact", (a, b)
    return rows, dict(
        case=path.stem,
        scale=scale,
        movie=movie,
        metadata=track,
        gpmd=count,
        fdsc=rows[-1]["packets"],
        fragments=ngroup,
        trun=runs,
        offsets32=(ngroup + 1) // 2,
        offsets64=ngroup // 2,
        roll=ngroup - 1,
        prol=ngroup - 1,
        restarted=status.split()[2],
        repacked=len(result),
        libheif=a,
        rust=b,
    )


def check(args):
    files = [
        f.resolve()
        for f in inputs(args.media, args.fetch)
        if f.name in ("bear-1280x720-hevc.mp4", "bear-av1-opus.mp4")
    ]
    sensor = [
        f.resolve()
        for f in inputs(
            Path(os.getenv("P232_SENSORS", args.media)),
            args.fetch,
            Path(__file__).with_name("sensors.csv"),
        )
    ]
    assert len(files) == len(sensor) == 2
    packets = []
    with chdir(args.run):
        for cases, name in ((files, "base"), (sensor, "metadata")):
            rows = []
            for path in cases:
                entries, summary = external(args, path, name == "metadata")
                packets.extend(entries)
                rows.append(summary)
            write(args.report, "p232-" + name, rows)
    write(args.report, "p232-physical", packets)
