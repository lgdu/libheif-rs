// SPDX-License-Identifier: LGPL-3.0-or-later
// Common fixture geometry. Both clients call the public headers directly.
#pragma once
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <libheif/heif.h>
#include <assert.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static void checked(struct heif_error e) {
    if (e.code) {
        fprintf(stderr, "%d/%d %s\n", e.code, e.subcode, e.message ? e.message : "");
        exit(2);
    }
}

struct Frame {
    int width, height, depth, components;
    enum heif_colorspace space;
    enum heif_chroma chroma;
};

struct Job {
    enum heif_compression_format codec;
    struct Frame frame;
    int encode, quality, pair, drop_alpha, rotate;
    const char *input, *output;
};

static struct Job parse_job(int argc, char **argv) {
    assert(argc == 10);
    Dl_info lib;
    struct stat loaded, expected;
    assert(dladdr((void*)heif_context_encode_image, &lib));
    assert(!stat(lib.dli_fname, &loaded) && !stat(argv[1], &expected));
    assert(loaded.st_dev == expected.st_dev && loaded.st_ino == expected.st_ino);
    struct Job j;
    j.encode = !strcmp(argv[2], "encode");
    assert(j.encode || !strcmp(argv[2], "decode"));
    j.codec = !strcmp(argv[3], "heic") ? heif_compression_HEVC : heif_compression_AV1;
    assert(j.codec == heif_compression_HEVC || !strcmp(argv[3], "avif"));
    j.pair = !strcmp(argv[4], "pair");
    j.rotate = !strcmp(argv[4], "rot90");
    j.drop_alpha = !strcmp(argv[4], "opaque");
    j.frame.width = atoi(argv[5]);
    j.frame.height = atoi(argv[6]);
    j.quality = atoi(argv[7]); // -1 selects lossless
    j.input = argv[8];
    j.output = argv[9];
    assert(j.frame.width > 0 && j.frame.width < 65536 && j.frame.height > 0 && j.frame.height < 65536);
    int planar = !strcmp(argv[4], "420p8") || !strcmp(argv[4], "420p10");
    int alpha = !strcmp(argv[4], "rgba") || (j.encode && j.drop_alpha);
    assert(planar || j.rotate || j.pair || alpha || j.drop_alpha || !strcmp(argv[4], "rgb"));
    j.frame.depth = !strcmp(argv[4], "420p10") ? 10 : 8;
    j.frame.components = planar ? 1 : (alpha ? 4 : 3);
    j.frame.space = planar ? heif_colorspace_YCbCr : heif_colorspace_RGB;
    j.frame.chroma = planar ? heif_chroma_420 :
        (alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB);
    return j;
}

struct Layout {
    enum heif_channel channel;
    int width, height;
    size_t row;
};

static int plane_count(struct Frame f) {
    return f.space == heif_colorspace_RGB ? 1 : 3;
}

static struct Layout layout(struct Frame f, int p) {
    static const enum heif_channel yuv[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr};
    struct Layout plane;
    plane.channel = f.space == heif_colorspace_RGB ? heif_channel_interleaved : yuv[p];
    plane.width = p ? (f.width + 1) / 2 : f.width;
    plane.height = p ? (f.height + 1) / 2 : f.height;
    plane.row = (size_t)plane.width * f.components * ((f.depth + 7) / 8);
    return plane;
}

static int identity(struct Job j) {
    return j.frame.space == heif_colorspace_RGB && j.quality < 0;
}

static struct heif_color_profile_nclx *profile(struct Job j, struct heif_encoding_options *o) {
#ifdef HEIF_TEST_SHARP
    assert(j.frame.space == heif_colorspace_RGB && !identity(j));
    heif_color_conversion_options_set_defaults(&o->color_conversion_options);
    assert(o->color_conversion_options.version == 1);
    assert(o->color_conversion_options.preferred_chroma_downsampling_algorithm == heif_chroma_downsampling_sharp_yuv);
    assert(o->color_conversion_options.preferred_chroma_upsampling_algorithm == heif_chroma_upsampling_bilinear);
    assert(o->color_conversion_options.only_use_preferred_chroma_algorithm);
#endif
    o->save_alpha_channel = !j.drop_alpha;
    if (j.rotate) o->image_orientation = heif_orientation_rotate_90_cw;
    if (j.frame.space == heif_colorspace_RGB && !identity(j)) return NULL;
    struct heif_color_profile_nclx *n = heif_nclx_color_profile_alloc();
    assert(n);
    checked(heif_nclx_color_profile_set_color_primaries(n, 1));
    checked(heif_nclx_color_profile_set_transfer_characteristics(n, 13));
    checked(heif_nclx_color_profile_set_matrix_coefficients(n, identity(j) ? 0 : 6));
    n->full_range_flag = 1;
    o->output_nclx_profile = n;
    o->macOS_compatibility_workaround_no_nclx_profile = 0;
    return n;
}

static struct heif_error verify_bytes(const char *path, const void *data, size_t size) {
    assert(size && data);
    FILE *file = fopen(path, "rb");
    assert(file);
    const unsigned char *bytes = (const unsigned char*)data;
    while (size) {
        unsigned char buf[4096];
        size_t n = size < sizeof(buf) ? size : sizeof(buf);
        assert(fread(buf, 1, n, file) == n);
        assert(!memcmp(bytes, buf, n));
        size -= n;
        bytes += n;
    }
    assert(fgetc(file) == EOF && !ferror(file));
    assert(!fclose(file));
    struct heif_error ok = {heif_error_Ok, heif_suberror_Unspecified, NULL};
    return ok;
}

static struct heif_error sink_error(void) {
    struct heif_error err = {heif_error_Encoding_error, heif_suberror_Cannot_write_output_data, "sink full"};
    return err;
}

static struct Frame first_image(struct Job job) {
    // For a multi-image context, make the other image distinguishable by geometry.
    struct Frame small = job.frame;
    small.width = 64;
    small.height = 32;
    return small;
}
