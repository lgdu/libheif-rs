# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent pixel centres, luminance, cross-gamut gain and coverage for nested graphs."""

import numpy as np
from common import CODECS, LIBS, OK, WORK, check, fnv, one, run, save
from gamut import gamut


def bilinear(src):
    h, w = src.shape[:2]
    j, i = np.indices((114, 108))
    x = np.clip((i + 0.5) * w / 108 - 0.5, 0, w - 1)
    y = np.clip((j + 0.5) * h / 114 - 0.5, 0, h - 1)
    u, v = x.astype(int), y.astype(int)
    r, b = np.minimum(u + 1, w - 1), np.minimum(v + 1, h - 1)
    dx, dy = (x - u)[..., None], (y - v)[..., None]
    return (src[v, u] * (1 - dx) + src[v, r] * dx) * (1 - dy) + (
        src[b, u] * (1 - dx) + src[b, r] * dx
    ) * dy


def brightness(transfer, rgb):
    e = rgb.astype(float) / 1023
    if transfer == "pq":
        p = e ** (1 / 78.84375)
        return (np.maximum(p - 0.8359375, 0) / (18.8515625 - 18.6875 * p)) ** (1 / 0.1593017578125) * (
            10000 / 203
        )
    scene = np.where(e <= 0.5, e**2 / 3, (np.exp((e - 0.55991073) / 0.17883277) + 0.28466892) / 12)
    return scene * ((scene @ [0.2627, 0.678, 0.0593]) ** 0.2 * (1000 / 203))[..., None]


def compose(base, tex, stops, target):
    if stops < 2:
        lower = np.array([0.0, -0.125, -0.25])
        upper = np.array([2.0, 1.25, 1.5])
        log = lower + (upper - lower) * (tex ** [1.0, 2.0, 0.8])
        p3 = (base @ gamut(9, 12).T + [0.0, 1 / 64, 1 / 32]) * np.exp2(log * ((stops - 2) / 2)) - [
            1 / 64,
            0.0,
            1 / 32,
        ]
        rendered = p3 @ gamut(12, target).T
    else:
        rendered = base @ gamut(9, target).T
    return np.floor(np.clip(rendered / (2**stops), 0, 1) * 65535 + 0.5).astype("<u2")


def canvas(pieces, step, layer, w, h):
    tiles = pieces.copy()
    if step >= 1:
        tiles[0] = tiles[1]
    if step >= 2:
        tiles[3] = tiles[2]
    ul, ur, ll, lr = tiles
    top = np.hstack((np.rot90(ul), np.rot90(ur, 2)))
    bottom = np.hstack((np.rot90(ll, 3), np.fliplr(lr)))
    inner = np.rot90(np.vstack((top, bottom))[4:124, 4:124])
    if layer == "base":
        return np.flipud(inner[2:116, 4:112])
    if layer == "gain":
        return np.fliplr(inner[23 : 23 + h, 15 : 15 + w])
    return np.rot90(inner[17:114, 9:98], 3)


layers = {
    "base": ("rgb10", "<u2", 3, 1, 14),
    "gain": ("gain", "u1", 3, 1, 10),
    "alpha": ("alpha", "<u2", 1, 99, 99),
}


def leaves(c, layer):
    _, fmt, n, space, chroma = layers[layer]
    items = []
    for i in range(4):
        f = f"cascade-{layer}-{i}.{c}"
        decoded = []
        for side in LIBS:
            r = one(side, "probe", f, "serial", 0, 1, 0, space, chroma, "leaf.raw")
            check(r[5] == OK and not r[7], c, f, side, r)
            decoded.append((WORK / "leaf.raw").read_bytes())
        check(decoded[0] == decoded[1], f)
        items.append(np.frombuffer(decoded[0], fmt).reshape(64, 64, n))
    return items


def layers_c(c, transfer, step, records):
    f = f"view-{step}"
    for i in (0, 2, 11, 12, 22, 23):
        layer = {0: "base", 11: "gain", 22: "alpha"}.get(i)
        for op in ("serial", "parallel"):
            ext, _, _, space, chroma = layers[layer] if layer else ("", None, None, 99, 99)
            outputs = []
            for reader in LIBS:
                result = one(reader, "probe", f"{f}.{c}", op, i, 1, 0, space, chroma, "view.raw")
                check(result[5] == OK and not result[7], c, transfer, i, result)
                outputs.append((result, (WORK / "view.raw").read_bytes()))
            check(outputs[0] == outputs[1], c, transfer, i, outputs[0][0], outputs[1][0])
            if layer:
                check(outputs[0][1] == (WORK / f"{f}.{ext}").read_bytes(), c, transfer, i)
            records.append([c, transfer, step, i, op, layer or "grid", fnv(outputs[0][1])])


def assess(c, transfer, records):
    run("./cascade", c, transfer, timeout=90)
    gw, gh = (75, 79) if c == "avif" else (72, 76)
    raw = {layer: leaves(c, layer) for layer in layers}
    for step in range(3):
        f = f"view-{step}"
        layers_c(c, transfer, step, records)
        expected = {}
        for name, (ext, fmt, n, _, _) in layers.items():
            ref = canvas(raw[name], step, name, gw, gh)
            actual = np.fromfile(WORK / f"{f}.{ext}", fmt).reshape(ref.shape)
            check(
                np.array_equal(actual, ref),
                c,
                transfer,
                step,
                name,
                int(np.sum(actual != ref)),
                actual[0, 0],
                ref[0, 0],
            )
            expected[name] = ref
        mask = expected["alpha"][:, :, 0]
        y, x = np.indices((114, 108))
        alpha = mask[y * 89 // 114, x * 97 // 108]
        check(np.array_equal(alpha, np.fromfile(WORK / f"{f}.expanded", "<u2").reshape(alpha.shape)))
        coverage = np.rint(alpha.astype(float) * (65535 / 1023)).astype("<u2")
        tex = bilinear(expected["gain"] / 255.0)
        base = brightness(transfer, expected["base"])
        hot = int(((base.max(axis=2) > 1) & (alpha > 0) & (alpha < 1023)).sum())
        check(hot > 1000, hot)
        for display, target in [("Srgb", 1), ("DisplayP3", 12), ("Bt2020", 9)]:
            for stops in (0, 1, 2):
                ref = compose(base, tex, stops, target)
                rgb = np.fromfile(WORK / f"{f}-{display}-{stops}.rgba", "<u2").reshape(114, 108, 4)
                check(np.array_equal(coverage, rgb[:, :, 3]))
                diff = np.abs(ref.astype(int) - rgb[:, :, :3])
                check(
                    diff.max() == 0,
                    c,
                    transfer,
                    step,
                    display,
                    stops,
                    diff.max(),
                    int(np.sum(diff != 0)),
                    rgb[0, 0, :3],
                    ref[0, 0],
                )
                yield [
                    c,
                    transfer,
                    step,
                    gw,
                    gh,
                    display,
                    stops,
                    hot,
                    int((diff != 0).sum()),
                    diff.max(),
                    fnv(rgb.tobytes()),
                ]


def main():
    rows = []
    records = []
    for c in CODECS:
        for t in ("pq", "hlg"):
            rows.extend(assess(c, t, records))
    save("cascade-c", "codec transfer edit item mode output hash", records)
    save(
        "cascade",
        "codec transfer edit gain_width gain_height output stops translucent_hdr changed_rgb max_delta rgba16",
        rows,
    )


if __name__ == "__main__":
    main()
