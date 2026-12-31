# SPDX-License-Identifier: LGPL-3.0-or-later
"""L2T2 scalable AVIF, with either sequence header location."""
from common import WORK, LIBS, OK, check, one, run
from temporal import inputs
from panels import save


def main():
    trace = run("./temporal", "--joint")
    check(trace == [
        "0,771,0.0,0.1,1.0,1.1,0.0,0.1,1.0,1.1",
        "1,769,0.0,0.1,0.0,0.1", "2,259,0.0,1.0,0.0,1.0", "3,257,0.0,0.0",
    ], trace)
    data = (WORK / "joint.obu").read_bytes()
    for cfg in range(2):
        for op in range(4):
            path = WORK / f"joint-{cfg}-{op}.avif"
            path.write_bytes(inputs(data, cfg, op, 64 if op < 2 else 32))
    frames = []
    for line in run("./joint-rs"):
        cfg, op, i, threads, sid, tid, packet = map(int, line.split(","))
        sample = (WORK / f"joint-{op}-{packet}.yuv").read_bytes()
        check(len(sample) == (6144 if sid else 1536), line)
        check(packet == (2 * i + 1 if op < 2 else i), line)
        frames.append((cfg, op, i, threads, sid, tid, len(sample), "exact"))
    check(len(set(frames)) == len(frames) == 48)
    save("joint", "config point frame threads spatial temporal bytes dav1d", frames)
    previews = []
    for cfg in range(2):
        for op in range(4):
            path = WORK / f"joint-{cfg}-{op}.avif"
            for strict, cap in [(0, 8), (0, 7), (1, 8)]:
                row = [cfg, op, strict, cap]
                for side in LIBS:
                    out = WORK / "joint-preview.yuv"
                    out.write_bytes(b"")
                    f = one(side, "probe", path, "decode", 1, strict, 0, 99, 99, out, cap)
                    check(f[0] == f[1] == f[3] == OK, f)
                    ref = (WORK / f"joint-{op}-{int(op < 2)}.yuv").read_bytes()
                    row += [f[5], "exact" if out.read_bytes() == ref else "different" if f[5] == OK else "-"]
                upstream = [OK, "exact"] if op < 2 else ["2/129", "-"]
                rust = ["4/0", "-"] if strict else ["6/1000", "-"] if cap < 8 else [OK, "exact"]
                check(row[4:] == upstream + rust, row)
                previews.append(row)
    save("joint-preview", "config point strict cap upstream upstream_pixels rust rust_pixels", previews)


if __name__ == "__main__":
    main()
