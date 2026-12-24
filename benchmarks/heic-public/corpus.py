# SPDX-License-Identifier: LGPL-3.0-or-later
"""Pinned public HEIC fixtures. Offline by default, no globbing private folders."""
import csv
import hashlib
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory
from urllib.parse import quote
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
WORK = ROOT / 'target/heic-public'
LIBHEIF = ROOT / 'target/libheif-bench/libheif-1.23.7'
RAW = {
    'imazen': 'imazen/heic/8129717d0510efe0d78019fe08d88bb4fda0c439',
    'h265': 'gen2brain/h265/a454857e5c410c66a850d16a4381e9058ff18a3b',
    'heic-rs': 'tbraun96/heic-rs/6d22e9208ec35399cf1e886fc9be9fe99ed222d2',
    'pillow-heif': 'bigcat88/pillow_heif/43c45d46a2f8d1fa89a47bedf9a988b3a684cc4e',
}
SOURCES = ('libheif', 'heic.fyi', *RAW)
CHARTS = 'https://heic.fyi/samples/heic-fyi-sample-files.zip'
ARCHIVE_SHA = 'd4a393f671a17f02c54392ac06dfbc2961710cec5d2c6f354c08f0268b7d076c'
ARCHIVE_SIZE = 10_338_373


def require(condition, message):
    if not condition:
        raise ValueError(message)


def manifest(file=HERE / 'samples.csv'):
    with file.open(newline='', encoding='utf-8') as stream:
        rows = list(csv.DictReader(stream))
    names, hashes = set(), set()
    for row in rows:
        name, source, sha = row['path'], row['source'], row['sha256']
        require(source in SOURCES and re.fullmatch(r'[A-Za-z0-9._/-]+', name)
                and not set(name.split('/')) & {'', '.', '..'}, f'unexpected sample {name}')
        require(row['category'] in ('still', 'sequence', 'damaged', 'avif', 'jpeg')
                and 0 < int(row['bytes']) <= 16 << 20, f'unexpected category or size {name}')
        require(re.fullmatch('[0-9a-f]{64}', sha) and sha not in hashes
                and (source, name) not in names, f'invalid or duplicate sample {name}')
        names.add((source, name))
        hashes.add(sha)
    require(rows, 'empty manifest')
    return rows


def verify(path, size, sha):
    require(path.is_file(), f'missing {path.name}, build libheif or use --download')
    require(path.stat().st_size == size and hashlib.sha256(path.read_bytes()).hexdigest() == sha,
            f'checksum or size mismatch for {path.name}')


def download(url, path, size, sha):
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        with TemporaryDirectory(dir=path.parent) as tmp:
            part = Path(tmp)/path.name
            subprocess.run(['curl', '-fsSL', '--proto', '=https', '--proto-redir', '=https',
                            '--max-time', '90', '--retry', '3', '--max-filesize', str(size),
                            url, '-o', part], check=True)
            verify(part, size, sha)
            part.replace(path)
    verify(path, size, sha)


def charts(data, rows):
    archive = data / 'heic-fyi-sample-files.zip'
    download(CHARTS, archive, ARCHIVE_SIZE, ARCHIVE_SHA)
    # Only read pinned members. The archive also contains generator source.
    with ZipFile(archive) as bundle:
        for row in rows:
            path = data / 'heic.fyi' / row['path']
            if path.exists():
                continue
            member = bundle.getinfo('heic-fyi-sample-files/' + row['path'])
            require(member.file_size == int(row['bytes']), f'zip size mismatch {path.name}')
            path.parent.mkdir(parents=True, exist_ok=True)
            with TemporaryDirectory(dir=path.parent) as tmp:
                part = Path(tmp)/path.name
                part.write_bytes(bundle.read(member))
                verify(part, member.file_size, row['sha256'])
                part.replace(path)


def prepare(rows, data, fetch):
    chart_rows = [r for r in rows if r['source'] == 'heic.fyi']
    if fetch and any(not (data/'heic.fyi'/r['path']).exists() for r in chart_rows):
        charts(data, chart_rows)
    files = []
    for row in rows:
        name, source = row['path'], row['source']
        path = (LIBHEIF if source == 'libheif' else data/source) / name
        size, sha = int(row['bytes']), row['sha256']
        if fetch and source in RAW:
            url = f'https://raw.githubusercontent.com/{RAW[source]}/{quote(name)}'
            download(url, path, size, sha)
        else:
            verify(path, size, sha)
        files.append((row, path))
    return files
