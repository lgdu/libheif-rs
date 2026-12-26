#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare all six packed outputs over solid and checkerboard backgrounds."""

import argparse
import csv
from itertools import product
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from compare import LIB, ROOT, TARGET, require
from planes import parse


# Compile once against the original headers. Share the client identity check,
# channel validation and visible row digests, with 12 requests per handle.
DRIVER = r'''
#define main single_request_main
#include "client.c"
#undef main
#include <assert.h>

int main(int argc, char** argv) {
    assert(argc == 3 && same_version() && same_library(argv[1]));
    assert(!heif_init(NULL).code);
    heif_context* ctx = heif_context_alloc();
    heif_image_handle* h = NULL;
    assert(ctx && !heif_context_read_from_file(ctx, argv[2], NULL).code);
    assert(!heif_context_get_primary_image_handle(ctx, &h).code && h);
    heif_context_free(ctx);
    heif_colorspace space;
    heif_chroma chroma;
    assert(heif_image_handle_has_alpha_channel(h));
    assert(!heif_image_handle_get_preferred_decoding_colorspace(h, &space, &chroma).code);
    heif_decoding_options* o = heif_decoding_options_alloc();
    heif_color_conversion_options_ext* bg = heif_color_conversion_options_ext_alloc();
    EVP_MD_CTX* md = EVP_MD_CTX_new();
    assert(o && bg && md);
    o->color_conversion_options_ext = bg;
    bg->background_red = 64913;
    bg->background_green = 31223;
    bg->background_blue = 15106;
    bg->secondary_background_red = 322;
    bg->secondary_background_green = 41226;
    bg->secondary_background_blue = 54034;
    bg->checkerboard_square_size = 7;
    for (int mode = 1; mode <= 2; mode++) {
        bg->alpha_composition_mode = (heif_alpha_composition_mode)mode;
        for (int fmt = 10; fmt <= 15; fmt++) {
            heif_image* image = NULL;
            assert(!heif_decode_image(h, &image, heif_colorspace_RGB, (heif_chroma)fmt, o).code);
            assert(image && heif_image_get_colorspace(image) == heif_colorspace_RGB);
            assert(heif_image_get_chroma_format(image) == (heif_chroma)fmt);
            printf("pref=%d/%d,", (int)space, (int)chroma);
            assert(!report(image, md));
            heif_image_release(image);
        }
    }
    EVP_MD_CTX_free(md);
    heif_color_conversion_options_ext_free(bg);
    heif_decoding_options_free(o);
    heif_image_handle_release(h);
    heif_deinit();
    return 0;
}
'''
REQUESTS = list(product(('solid', 'checkerboard'), ('rgb8', 'rgba8', 'rgb-be', 'rgba-be', 'rgb-le', 'rgba-le')))


def read(client, lib, image):
    env = dict(os.environ, LD_BIND_NOW='1')
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (str(lib.parent), env.get('LD_LIBRARY_PATH'))))
    records = subprocess.check_output([client, lib, image], env=env, text=True, timeout=120)
    return [parse(line) for line in records.splitlines()]


def run(args, temp):
    original = args.prefix.absolute() / 'lib/libheif.so.1'
    rust = args.rust.absolute()
    require(not original.samefile(rust), 'expected distinct libraries')
    client = temp / 'background'
    subprocess.run([os.getenv('CC', 'cc'), '-std=c11', '-O2', '-fPIC', '-Wall', '-Wextra', '-Werror',
                    '-Wno-deprecated-declarations', '-I', Path(__file__).parent, '-I', args.prefix / 'include',
                    '-L', original.parent, '-x', 'c', '-', '-lheif', '-ldl', '-lcrypto', '-o', client],
                   input=DRIVER, text=True, check=True)
    fixtures = product(('heic', 'avif'), ('sdr', 'pq', 'hlg'), ('8', '10', '12'), ('straight', 'prem'))
    rows = []
    for key in fixtures:
        with TemporaryDirectory(dir=temp) as folder:
            subprocess.run([args.gain_alpha.absolute(), *key, '1'], cwd=folder, check=True, timeout=60)
            a, b = [read(client, lib, Path(folder) / 'source.heif') for lib in (original, rust)]
            for request, left, right in zip(REQUESTS, a, b, strict=True):
                require(left == right and left.ok and set(left.planes) == {'packed'},
                        f'{key} {request}: {left.text} != {right.text}')
                rows.append([*key, *request, left.preferred, left.layout, left.planes['packed'], 'exact'])
    require(len(rows) == 432, 'incomplete background comparison')
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api')
    parser.add_argument('--prefix', type=Path, default=LIB / 'install')
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--gain-alpha', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    args.work.mkdir(exist_ok=True, parents=True)
    output = args.work / 'c-background.csv'
    golden = ROOT / 'docs' / output.name
    require(output.resolve() != golden.resolve(), 'do not overwrite the baseline')
    with TemporaryDirectory(dir=args.work) as folder:
        rows = run(args, Path(folder))
    with output.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow('codec transfer alpha_bits association background format preferred layout sha256 result'.split())
        writer.writerows(rows)
    if args.check:
        require(output.read_bytes() == golden.read_bytes(), 'background comparison changed')
    print(output, len(rows), 'exact')


if __name__ == '__main__':
    main()
