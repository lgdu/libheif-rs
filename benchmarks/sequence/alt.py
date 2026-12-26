#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read alternative encoders against libheif, using only generated inputs."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, replace
from pathlib import Path
import struct
import sys
from tempfile import TemporaryDirectory
from xml.etree import ElementTree
from interop import ROOT, require
from j2k import invoke, metrics, source
from profiles import save

DURATIONS = (100, 250, 400, 33, 71)
TOOLS = ('rust', 'libheif')
PLUGINS = ('rav1e', 'svt', 'kvazaar')


@dataclass(frozen=True)
class Case:
    plugin: str
    kind: str
    name: str
    depth: int = 8
    chroma: int = 1
    quality: str = '70'
    alpha: int = 0
    key: int = 1
    width: int = 128
    height: int = 128
    speed: int = -1
    threads: int = 1

    @property
    def times(self):
        return DURATIONS if self.kind == 'movie' else (0,)

    @property
    def reader(self):
        return 'libde265' if self.plugin == 'kvazaar' else 'dav1d'

    def command(self, path):
        return (
            'encode',
            self.kind,
            self.plugin,
            self.width,
            self.height,
            self.chroma,
            self.depth,
            self.quality,
            path,
            ','.join(map(str, self.times)),
            2,
            'intra' if self.key == 1 else 'p',
            self.key,
            self.alpha,
            self.speed,
            self.threads if self.plugin != 'kvazaar' else 0,
        )

    def input(self, tmp):
        pictures = [
            source(self.width, self.height, self.chroma, self.depth, i) for i in range(len(self.times))
        ]
        masks = [
            source(self.width, self.height, 0, self.alpha, i + 9) if self.alpha else b''
            for i in range(len(self.times))
        ]
        (tmp / 'raw').write_bytes(b''.join(a + b for a, b in zip(pictures, masks)))
        return pictures, masks

    def unpack(self, data, pictures, masks):
        size = len(pictures[0])
        step = 24 + size + len(masks[0])
        times = self.times * (2 if self.kind == 'movie' else 1)
        require(len(data) == step * len(times), 'frame count or plane sizes')
        for i, dt in enumerate(times):
            hdr = struct.unpack_from('<6I', data, i * step)
            require(hdr == (self.width, self.height, self.chroma, self.depth, dt, self.alpha), str(hdr))
        if self.kind == 'movie':
            require(data[: len(data) // 2] == data[len(data) // 2 :], 'loop changed')
        color = b''.join(data[i + 24 : i + 24 + size] for i in range(0, step * len(pictures), step))
        mask = b''.join(data[i + 24 + size : i + step] for i in range(0, step * len(pictures), step))
        return color, mask


def cases():
    for plugin in PLUGINS:
        for kind in ('still', 'movie'):
            base = Case(plugin, kind, 'q70')
            yield base
            yield replace(base, name='default', quality='default', threads=4)
            yield replace(base, name='alpha', alpha=8)
            if kind == 'movie':
                yield replace(base, name='gop2', key=2)
                yield replace(base, name='gop3-alpha', key=3, alpha=8)
            else:
                yield replace(base, name='odd', width=61, height=45)
                yield replace(base, name='odd-alpha', width=61, height=45, alpha=8)
            if plugin == 'kvazaar':
                yield replace(base, name='lossless', quality='lossless')
                yield replace(base, name='gray', quality='lossless', chroma=0)
            else:
                yield replace(base, name='10bit', depth=10)
                yield replace(base, name='10bit-alpha', depth=10, alpha=10)
                yield replace(base, name='speed', speed=9, threads=2)
            if plugin == 'rav1e':
                for c in (1, 2, 3):
                    yield replace(base, name=f'12bit-{c}', depth=12, chroma=c)
                    yield replace(base, name=f'12bit-{c}-alpha', depth=12, chroma=c, alpha=12)
            if kind == 'movie' and plugin == 'svt':
                for speed in (-1, 10, 12):
                    yield replace(
                        base,
                        name=f'10bit-inter-{speed if speed >= 0 else "auto"}',
                        depth=10,
                        key=2,
                        speed=speed,
                    )


def compare(work, tools, case):
    c = case
    with TemporaryDirectory(dir=work) as d:
        tmp = Path(d)
        pictures, masks = c.input(tmp)
        outputs = []
        packets = []
        rows = []
        movie = c.kind == 'movie'
        frames = 2 * len(c.times) if movie else 1
        for writer, tool in tools.items():
            invoke(tmp, tool, *c.command(writer), timeout=120)
            if c.name == 'default':
                explicit = replace(c, quality='0' if c.plugin == 'rav1e' else '50')
                invoke(tmp, tool, *explicit.command('explicit'), timeout=120)
                require(
                    (tmp / writer).read_bytes() == (tmp / 'explicit').read_bytes(),
                    'unexpected default quality',
                )
            args = (c.kind, c.reader, writer, 'out')
            info = invoke(tmp, tools['rust'], 'seek', *args, timeout=120).strip()
            buf = (tmp / 'out').read_bytes()
            color, alpha = c.unpack(buf, pictures, masks)
            invoke(tmp, tools['libheif'], 'decode', *args, timeout=120)
            require(
                (tmp / 'out').read_bytes() == buf,
                f'{writer}: two readers disagree on native samples or timing',
            )
            config = (tmp / 'out.config').read_bytes()
            packet = (tmp / 'out.packet').read_bytes()
            packets.append(packet)
            require(
                len(config) >= (23 if c.plugin == 'kvazaar' else 4) and len(packet) > 0,
                'missing config or payload',
            )
            if movie:
                sync, auxsync = info.split()
                if writer == 'rust':
                    expected = ','.join(map(str, range(0, len(c.times), c.key)))
                    require(
                        sync == expected and auxsync == (expected if c.alpha else '-'),
                        f'{info} != {expected}',
                    )
            else:
                sync, auxsync = '-', '-'
            size = (tmp / writer).stat().st_size
            err, psnr = metrics(b''.join(pictures), color, c.depth)
            ae, ap = metrics(b''.join(masks), alpha, c.alpha) if c.alpha else ('', '')
            require(c.quality != 'lossless' or (err == 0 and not ae), 'lossless changed input')
            aux = '-'
            if c.alpha:
                aux = c.plugin
                if writer == 'rust':
                    if c.plugin == 'svt':
                        aux = 'libaom'
                    if c.plugin == 'kvazaar' and movie:
                        aux = 'x265'
            rows.append(
                [
                    c.plugin,
                    c.kind,
                    c.name,
                    writer,
                    aux,
                    c.reader,
                    c.width,
                    c.height,
                    (400, 420, 422, 444)[c.chroma],
                    c.depth,
                    c.alpha,
                    c.quality,
                    c.key if movie else 0,
                    c.speed,
                    c.threads if c.plugin != 'kvazaar' else 0,
                    frames,
                    frames * 2 if movie else 0,
                    sync,
                    auxsync,
                    len(config),
                    config[:23].hex(),
                    size,
                    len(packet),
                    err,
                    psnr,
                    ae,
                    ap,
                    'exact',
                ]
            )
            outputs.append((size, psnr, color, alpha))
        (s1, p1, y1, a1), (s2, p2, y2, a2) = outputs
        prefix = [c.plugin, c.kind, c.name]
        summary = [
            *prefix,
            s1,
            s2,
            s1 - s2,
            f'{(s1 / s2 - 1) * 100:.3f}',
            p1,
            p2,
            f'{float(p1) - float(p2):.4f}' if 'inf' not in (p1, p2) else '',
            int(packets[0] == packets[1]),
            int(y1 == y2),
            int(a1 == a2) if c.alpha else '',
        ]
        return rows, summary


def lossless(work, tools):
    for plugin in PLUGINS:
        for kind in ('still', 'movie'):
            c = Case(plugin, kind, 'lossless', quality='lossless')
            with TemporaryDirectory(dir=work) as d:
                tmp = Path(d)
                pictures, masks = c.input(tmp)
                for writer, tool in tools.items():
                    try:
                        invoke(tmp, tool, *c.command(writer), timeout=120)
                    except RuntimeError as e:
                        require(
                            writer == 'rust'
                            and plugin != 'kvazaar'
                            and 'lossless requires libaom' in str(e),
                            str(e),
                        )
                        require(not (tmp / writer).exists(), 'partial file')
                        yield [plugin, kind, writer, 'rejected', '', '']
                        continue
                    require(writer == 'libheif' or plugin == 'kvazaar', 'unexpected lossless support')
                    invoke(tmp, tools['libheif'], 'decode', kind, c.reader, writer, 'out')
                    data = (tmp / 'out').read_bytes()
                    invoke(tmp, tools['rust'], 'decode', kind, c.reader, writer, 'rust-out')
                    require(data == (tmp / 'rust-out').read_bytes(), 'inconsistent lossless readback')
                    color, _ = c.unpack(data, pictures, masks)
                    err, psnr = metrics(b''.join(pictures), color, 8)
                    require((not err) == (plugin == 'kvazaar'), 'changed native lossless capability')
                    yield [plugin, kind, writer, 'lossy' if err else 'exact', err, psnr]


def upstream(work):
    for suite in (
        'sequence_mixed_frame_size',
        'sequence_mixed_bit_depth',
        'sequence_null_options',
        'kvazaar_monochrome',
    ):
        root = ElementTree.parse(work / 'results' / (suite + '.xml')).find('testsuite')
        require(
            root is not None and all(root.get(k) == '0' for k in ('errors', 'failures', 'skipped')), suite
        )
        yield [suite, len(root.findall('testcase')), int(root.get('tests'))]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/alt-encoders')
    parser.add_argument('--check', action='store_true')
    a = parser.parse_args()
    work = a.work.resolve()
    require(sys.byteorder == 'little', 'little-endian planar words')
    tools = dict(zip(TOOLS, (work / 'alt-worker', work / 'alt-reference')))
    versions = invoke(work, tools['rust']).strip()
    print(versions)
    require(versions == 'rav1e 0.7.1 svt v2.3.0 kvazaar 2.3.2', 'encoder versions')
    require('libheif 1.23.7' in invoke(work, tools['libheif']), 'reference version')
    params = [s.split('\t') for s in invoke(work, tools['libheif'], 'params').splitlines()]
    require(len(params) == 17 and all(len(p) == 7 for p in params), 'parameter inventory')
    save(work, 'alt-parameters', 'plugin name type default minimum maximum choices', params, a.check)
    save(work, 'alt-upstream', 'suite executions assertions', list(upstream(work)), a.check)
    save(
        work,
        'alt-lossless',
        'plugin kind writer result max_error psnr_db',
        list(lossless(work, tools)),
        a.check,
    )
    rows = []
    summaries = []

    def run(c):
        try:
            return compare(work, tools, c)
        except Exception as exc:
            raise RuntimeError(f'{c}: {exc}') from exc

    with ThreadPoolExecutor(max_workers=2) as pool:
        for results, summary in pool.map(run, cases()):
            rows.extend(results)
            summaries.append(summary)
    save(
        work,
        'alt-interop',
        'plugin kind case writer alpha_encoder decoder width height chroma depth alpha_depth quality keyint speed threads frames seeks sync alpha_sync config_bytes header_hex file_bytes payload_bytes max_error psnr_db alpha_max_error alpha_psnr_db readback',
        rows,
        a.check,
    )
    save(
        work,
        'alt-encoding',
        'plugin kind case rust_bytes libheif_bytes delta_bytes delta_pct rust_psnr_db libheif_psnr_db delta_db same_payload same_color same_alpha',
        summaries,
        a.check,
    )
    print(len(rows), 'files,', sum(r[15] for r in rows), 'frames,', sum(r[16] for r in rows), 'seeks')


if __name__ == '__main__':
    main()
