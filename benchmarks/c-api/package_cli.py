#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise stock 1.23.7 command lines with either libheif.so.1 provider."""
import argparse
import csv
import os
from pathlib import Path
import platform
import struct
import subprocess
import tempfile
import zlib

ROOT = Path(__file__).resolve().parents[2]


def require(ok, message):
    if not ok:
        raise ValueError(message)


def png(depth, phase=0):
    # Use actual RGB16 input for 12-bit Bayer output, RGB8 for 8-bit.
    def chunk(tag, data):
        return struct.pack('>I', len(data)) + tag + data + struct.pack('>I', zlib.crc32(tag + data))

    pixels = bytearray()
    for y in range(64):
        pixels.append(0)
        for x in range(96):
            for v in (x * 7 + y, x + y * 5, x * 5 + y * 7):
                pixels.extend([(v + phase) % 256] * (depth // 8))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', 96, 64, depth, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(pixels)) + chunk(b'IEND', b''))


class Client:
    def __init__(self, args, work):
        self.bin = args.prefix / 'bin'
        self.work = work
        self.probe = args.probe
        self.providers = {'rust': args.prefix / 'lib', 'original': args.original, 'extra': args.extra}
        self.checks = []

    def run(self, provider, *args, check=True, isolated=False):
        env = dict(os.environ, LC_ALL='C', SDL_VIDEODRIVER='dummy', LD_BIND_NOW='1')
        env.pop('LIBHEIF_PLUGIN_PATH', None)
        if provider != 'rust':
            # The optional upstream oracle already contains built-in AV1/HEVC.
            env['LIBHEIF_PLUGIN_PATH'] = str(self.work / 'empty')
            env['LD_LIBRARY_PATH'] = str(self.providers[provider]) + ':' + env.get('LD_LIBRARY_PATH', '')
        if isolated:
            env['LIBHEIF_PLUGIN_PATH'] = str(self.work / 'empty')
        proc = subprocess.run(args, env=env, cwd=self.work, capture_output=True, timeout=30)
        require(proc.returncode >= 0 and (not check or proc.returncode == 0),
                (provider, args, proc.returncode, proc.stderr[-400:]))
        return proc.returncode, proc.stdout, proc.stderr

    def verify(self, name, values):
        require(values[0] and all(v == values[0] for v in values[1:]), name)
        self.checks.append(name)

    def report(self, output):
        with output.open('w', newline='') as f:
            writer = csv.writer(f, lineterminator='\n')
            writer.writerow(['arch', 'comparison', 'result'])
            for check in self.checks:
                writer.writerow([platform.machine(), check, 'equal'])
        print('Verified', len(self.checks), 'command comparisons')

    def inventory(self, rows):
        tools = sorted({r[1] for r in rows})
        require(len(tools) == 7 and len(rows) == 168, 'unexpected upstream CLI inventory')
        require((self.bin / 'heif-convert').readlink() == Path('heif-dec'), 'heif-convert')
        for tool in tools + ['heif-convert']:
            for provider, directory in self.providers.items():
                linked = self.run(provider, 'ldd', self.bin / tool)[1].decode()
                link = next(line for line in linked.splitlines() if 'libheif.so.1 =>' in line)
                require(Path(link.split(' => ')[1].split(' (')[0]).samefile(directory / 'libheif.so.1'),
                        (tool, provider, link))
            self.verify(tool + ' help', [self.run(p, self.bin / tool, '-h', check=False)
                                          for p in ('extra', 'rust')])

    def options(self, rows, output, development=False):
        # No input files: required arguments take the missing-argument path.
        # A trailing -h runs the parser without opening a window or encoding.
        with output.open('w', newline='') as f:
            writer = csv.writer(f, lineterminator='\n')
            writer.writerow(['tool', 'option', 'source', 'reference_exit', 'rust_exit', 'parser', 'output'])
            for _, tool, opt, detail, *rest in rows:
                tail = [] if detail.startswith(('required_argument', '需要参数')) else ['-h']
                ref = 'original' if development and opt in ('-v', '--version') else 'extra'
                original, rust = [self.run(p, self.bin / tool, opt, *tail, check=False, isolated=True)
                                  for p in (ref, 'rust')]
                unknown = any(msg in original[2] for msg in (b'unrecognized option', b'invalid option --'))
                status = 'unavailable' if unknown else 'recognized'
                equal = 'equal' if original == rust else 'different'
                writer.writerow([tool, opt, rest[-1], original[0], rust[0], status, equal])
                require(original == rust, (tool, opt, original[0], rust[0]))
                require(unknown == (not development and 'HEIF_ENABLE_EXPERIMENTAL_FEATURES' in detail), (tool, opt, status))
        self.checks.append('exit codes for all 168 spellings')

    def metadata(self):
        (self.work / 'caption.txt').write_text('metadata from HEIF\n')
        (self.work / 'item.ttl').write_text('<urn:photo> <urn:ref> <urn:test> .\n')
        for i in (1, 2):
            (self.work / f'f{i}.png').write_bytes(png(8))
        sources = [
            ('attachments', 'items.avif', ['--add-mime-item', 'text/plain', '--mime-item-name', 'caption',
                                          '--mime-item-file', 'caption.txt', '--turtle', 'item.ttl',
                                          '--embed-turtle', 'input.png']),
            ('components', 'ids.heif', ['-U', '--component-content-ids', 'input.png']),
        ]
        for name in ('binary', 'json'):
            flags = ['--binary-metadata-track'] if name == 'binary' else []
            cues = 'WEBVMT\n\n'
            for start, payload in [(0, '01020304'), (40, '05060708')]:
                if not flags:
                    payload = '{"sync":{"type":"tag.hex","data":"' + payload + '"}}'
                cues += f'00:00:00.{start:03} --> 00:00:00.{start+40:03}\n{payload}\n\n'
            (self.work / f'{name}.vmt').write_text(cues)
            sources.append(('track', name + '.avif', [
                '-S', '--fps', '25', *flags, '--metadata-track-uri', 'urn:sample',
                '--vmt-metadata', name + '.vmt', 'f1.png']))
        for kind, filename, args in sources:
            for writer in ('extra', 'rust'):
                path = self.work / (writer + '-' + filename)
                self.run(writer, self.bin / 'heif-enc', '-o', path, *args)
                for reader in ('extra', 'rust'):
                    self.run(reader, self.probe, kind, path)
            self.checks.append(filename + ' cross-read')

    def image(self, ext):
        paths = []
        for writer in ('original', 'rust'):
            path = self.work / f'{writer}.{ext}'
            self.run(writer, self.bin / 'heif-enc', '-q', '72', '-o', path, 'input.png')
            paths.append(path)
        self.verify(ext + ' file size', [path.stat().st_size for path in paths])
        info, raw, pngs, thumbs = [], [], [], []
        for path in paths:
            for reader in ('original', 'rust'):
                desc = self.run(reader, self.bin / 'heif-info', path)[1]
                require(b'image: 96x64' in desc, desc)
                info.append(desc)
                data = self.run(reader, self.bin / 'heif-test', '--decode-img', '1', path)[1]
                require(len(data) == 96 * 64 * 3 // 2, (reader, ext, len(data)))
                raw.append(data)
                for command in ('heif-dec', 'heif-convert', 'heif-thumbnailer'):
                    out = self.work / f'{path.stem}-{reader}-{ext}-{command}.png'
                    opts = ['-p', '-s', '48'] if command == 'heif-thumbnailer' else ['--strict']
                    self.run(reader, self.bin / command, *opts, path, out)
                    (thumbs if command == 'heif-thumbnailer' else pngs).append(out.read_bytes())
        # Exercise combined parser paths with real input on both providers.
        decoder = "libde265" if ext == "heic" else "dav1d"
        for n in (1, 2):
            for level in (0, 9):
                images = []
                for path in paths:
                    for reader in ("original", "rust"):
                        out = self.work / f"{reader}-{ext}-{n}-{level}-{path.stem}.png"
                        self.run(reader, self.bin / "heif-dec", "--strict", "--decoder", decoder,
                                 "--codec-threads", str(n), "--tile-threads", str(n),
                                 "--png-compression-level", str(level), path, out)
                        images.append(out.read_bytes())
                require(images[0].startswith(b"\x89PNG") and len(set(images)) == 1,
                        (ext, n, level, "combined decoder and PNG flags"))
        for codec in (['libde265'] if ext == 'heic' else ['dav1d', 'aom']):
            out = self.work / (codec + '.png')
            self.run('rust', self.bin / 'heif-dec', '--decoder', codec, paths[0], out)
            pngs.append(out.read_bytes())
        for label, values in [('info', info), ('YUV', raw), ('PNG', pngs), ('thumbnail', thumbs)]:
            self.verify(ext + ' ' + label, values)

    def bayer(self, bits):
        data = []
        for writer in ('extra', 'rust'):
            path = self.work / f'{writer}-{bits}.heif'
            self.run(writer, self.bin / 'heif-gen-bayer', '--bit-depth', str(bits), '-p', 'rggb',
                     'input.png' if bits == 8 else 'wide.png', path)
            for reader in ('extra', 'rust'):
                pixels = self.run(reader, self.probe, 'bayer', path)[1]
                require(len(pixels) == 96 * 64 * (1 if bits == 8 else 2), len(pixels))
                data.append(pixels)
        self.verify(f'Bayer {bits} RGGB', data)


def compare(root, output):
    """Reject missing presets, command comparisons or option probes."""
    output.mkdir(parents=True, exist_ok=True)
    arches = ('aarch64', 'x86_64')
    with (ROOT / 'docs/compatibility/cli.csv').open() as f:
        inventory = [(r[1], r[2], r[-1]) for r in list(csv.reader(f))[1:]]
    from package_public import EXPECTED, HEADER
    public = [HEADER]
    for arch in arches:
        directory = root / f'reports-{arch}'
        with (directory / 'p13-cli-public.csv').open() as stream:
            header, *data = csv.reader(stream)
            require(header == HEADER and data == [[arch, *map(str, row)] for row in EXPECTED],
                    f'{arch}: missing or different public CLI results')
            public.extend(data)
        require((directory / 'p13-installed.csv').read_bytes() == (ROOT / 'docs/c-read.csv').read_bytes(),
                f'{arch}: release module discovery changed the public results')
    with (output / 'p13-cli-public.csv').open('w') as stream:
        csv.writer(stream, lineterminator='\n').writerows(public)
    for key in ('presets', 'commands', 'options', 'development', 'metadata'):
        table = f'p13-{key}.csv'
        combined = []
        for arch in arches:
            with (root / f'reports-{arch}' / table).open() as f:
                reader = csv.DictReader(f)
                rows = list(reader)
            if key in ('options', 'development'):
                observed = [(r['tool'], r['option'], r['source']) for r in rows]
                require(observed == inventory and len(rows) == 168, 'incomplete CLI inventory')
                require(sum(r['parser'] == 'recognized' for r in rows) == (159 if key == 'options' else 168), 'CLI coverage')
                require(all(r['output'] == 'equal' and r['reference_exit'] == r['rust_exit']
                            for r in rows), 'CLI output mismatch')
                if combined:
                    require(combined == rows, 'architecture-dependent CLI parser')
                    continue
            else:
                require(all(r['arch'] == arch for r in rows), (arch, key))
                if key == 'presets':
                    expected = {'release': ('Release', 'shared', 'off', '5', '7'),
                                'release-noplugins': ('Release', 'shared', 'off', '0', '6'),
                                'develop': ('Debug', 'shared', 'passed', '0', '7'),
                                'testing': ('Debug', 'shared', 'passed', '0', '6'),
                                'fuzzing': ('Debug', 'static', 'off', '0', '0')}
                    columns = ('profile', 'library', 'ctest', 'modules', 'tools')
                    require(len(rows) == 5 and {r['preset']: tuple(r[k] for k in columns)
                                                for r in rows} == expected, (arch, key))
                else:
                    require(len({r['comparison'] for r in rows}) == len(rows) == (25 if key == 'commands' else 5) and
                            all(r['result'] == 'equal' for r in rows), (arch, key))
                if combined:
                    require([{**r, 'arch': arch} for r in combined] == rows, key)
            combined.extend(rows)
        with (output / table).open('w', newline='') as f:
            writer = csv.DictWriter(f, fieldnames=combined[0], lineterminator='\n')
            writer.writeheader()
            writer.writerows(combined)
        print(key, len(combined))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compare', type=Path)
    parser.add_argument('--development', action='store_true')
    parser.add_argument('--output', type=Path, required=True)
    for arg in ('prefix', 'original', 'extra', 'probe'):
        parser.add_argument('--' + arg, type=Path)
    args = parser.parse_args()
    if args.compare:
        compare(args.compare, args.output)
        return
    if not all([args.prefix, args.original, args.extra, args.probe]):
        parser.error('specify --compare or all four client paths')
    with (ROOT / 'docs/compatibility/cli.csv').open() as f:
        rows = list(csv.reader(f))[1:]
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        (work / 'empty').mkdir()
        (work / 'input.png').write_bytes(png(8))
        (work / 'wide.png').write_bytes(png(16))
        client = Client(args, work)
        client.inventory(rows)
        if args.development:
            client.checks.clear()
            client.options(rows, args.output / 'p13-development.csv', development=True)
            client.metadata()
            client.report(args.output / 'p13-metadata.csv')
            return
        client.options(rows, args.output / 'p13-options.csv')
        # Compare only the common built-ins. The release install also has
        # an additional libaom decoder provided by a loadable module.
        for tool, flag in [('heif-dec', '--list-decoders'), ('heif-view', '--list-decoders'),
                           ('heif-enc', '--list-encoders')]:
            client.verify(f'{tool} {flag}', [client.run(p, client.bin / tool, flag, isolated=True)
                                             for p in ('extra', 'rust')])
        for ext in ('heic', 'avif'):
            client.image(ext)
        # libheif 1.23.7 context.cc uses zlib bytes for XMP deflate and plain
        # bytes for Brotli. Its file.cc MIME writer uses the specified framing.
        for writer, entry in [('extra', 'write'), ('rust', 'write'), ('rust', 'xmp')]:
            path = work / f'{entry}-{writer}.avif'
            client.run(writer, args.probe, entry, path)
            for reader in ('extra', 'rust'):
                client.run(reader, args.probe, 'read', path)
        client.checks.append('deflate zlib Brotli XMP')
        for bits in (8, 12):
            client.bayer(bits)
        client.report(args.output / 'p13-commands.csv')


if __name__ == '__main__':
    main()
