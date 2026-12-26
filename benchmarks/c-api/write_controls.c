// SPDX-License-Identifier: LGPL-3.0-or-later
// Native high-depth inputs exercise the encoder and property writer without
// an RGB conversion. Reopen the detached bytes with a fresh context.
#define _GNU_SOURCE
#include <libheif/heif.h>
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static void check(heif_error e) {
    if (e.code) {
        fprintf(stderr, "%d/%d %s\n", e.code, e.subcode, e.message ? e.message : "");
        exit(2);
    }
}

static void orientations(void) {
    for (int i = 0; i <= 9; ++i) {
        printf("orientation,%d", i);
        for (int j = 0; j <= 9; ++j) printf(",%d", heif_orientation_concat(i, j));
        putchar('\n');
    }
}

struct Buffer {
    uint8_t *data;
    size_t size;
};

static heif_error append(heif_context *ctx, const void *bytes, size_t count, void *cookie) {
    struct Buffer *b = cookie;
    assert(ctx && bytes && count && count <= SIZE_MAX-b->size);
    b->data = realloc(b->data, b->size+count);
    assert(b->data);
    memcpy(b->data+b->size, bytes, count);
    b->size += count;
    return heif_error_success;
}

enum Profile { INHERIT, NCLX, ICC, BOTH, HIDE_NCLX, HIDE_BOTH_NCLX, NO_OPTIONS };
// Opaque synthetic bytes verify ICC transport. No color transform uses them.
static const uint8_t raw[] = {1, 0, 3, 4, 5, 0, 7, 88};

static void attach(heif_image *i, heif_encoding_options *o, heif_color_profile_nclx *n,
                   enum Profile mode) {
    n->color_primaries = 9;
    n->transfer_characteristics = mode == BOTH ? 18 : 16;
    n->matrix_coefficients = 9;
    n->full_range_flag = 0;
    check(heif_image_set_nclx_color_profile(i, n));
    if (mode != INHERIT) o->output_nclx_profile = n;
    if (mode == ICC || mode == BOTH || mode == HIDE_BOTH_NCLX)
        check(heif_image_set_raw_color_profile(i, "prof", raw, sizeof(raw)));
    o->save_two_colr_boxes_when_ICC_and_nclx_available = mode == BOTH || mode == HIDE_BOTH_NCLX;
    o->macOS_compatibility_workaround_no_nclx_profile = mode == HIDE_NCLX || mode == HIDE_BOTH_NCLX;
    const heif_content_light_level light = {1000, 325};
    const heif_mastering_display_colour_volume display = {
        {8500, 6550, 35400}, {39850, 2300, 14600}, 15635, 16450, 10000000, 50
    };
    const heif_ambient_viewing_environment ambient = {50000, 15635, 16450};
    heif_image_set_content_light_level(i, &light);
    heif_image_set_mastering_display_colour_volume(i, &display);
    heif_image_set_ambient_viewing_environment(i, &ambient);
    heif_image_set_nominal_diffuse_white_luminance(i, 2030000);
    heif_image_set_pixel_aspect_ratio(i, 4, 3);
}

static void inspect(const heif_image_handle *h) {
    size_t n = heif_image_handle_get_raw_color_profile_size(h);
    if (n) {
        uint8_t copy[sizeof(raw)];
        assert(n == sizeof(copy));
        check(heif_image_handle_get_raw_color_profile(h, copy));
        assert(!memcmp(copy, raw, n));
    }
    printf(",%08x/%zu", (unsigned)heif_image_handle_get_color_profile_type(h), n);
    heif_color_profile_nclx *p = NULL;
    heif_error e = heif_image_handle_get_nclx_color_profile(h, &p);
    if (e.code) printf(",%d/%d", e.code, e.subcode);
    else {
        assert(p);
        printf(",%d/%d/%d/%u", p->color_primaries, p->transfer_characteristics,
               p->matrix_coefficients, p->full_range_flag);
        heif_nclx_color_profile_free(p);
    }
    heif_content_light_level light = {0};
    heif_mastering_display_colour_volume display = {0};
    heif_ambient_viewing_environment ambient = {0};
    uint32_t x = 0, y = 0;
    assert(heif_image_handle_get_content_light_level(h, &light));
    assert(heif_image_handle_get_mastering_display_colour_volume(h, &display));
    assert(heif_image_handle_get_ambient_viewing_environment(h, &ambient));
    assert(heif_image_handle_has_nominal_diffuse_white_luminance(h));
    assert(heif_image_handle_get_pixel_aspect_ratio(h, &x, &y));
    printf(",%u/%u,%u/%u/%u/%u,%u/%u/%u,%u,%u/%u", light.max_content_light_level,
           light.max_pic_average_light_level, display.display_primaries_x[2], display.white_point_y,
           display.max_display_mastering_luminance, display.min_display_mastering_luminance,
           ambient.ambient_illumination, ambient.ambient_light_x, ambient.ambient_light_y,
           heif_image_handle_get_nominal_diffuse_white_luminance(h), x, y);
}

static uint16_t sample(int k, int x, int y, int depth) {
    return (16 << (depth-8)) + (13*x + 67*k + 79*y) % (215 << (depth-8));
}

static uint64_t hash_pixels(heif_image *i, int depth, heif_orientation orientation) {
    uint64_t hash = UINT64_C(14695981039346656037);
    int planes = heif_image_get_colorspace(i) == heif_colorspace_monochrome ? 1 : 3;
    for (int k = 0; k < planes; ++k) {
        int w = heif_image_get_width(i, k), h = heif_image_get_height(i, k);
        assert(heif_image_get_bits_per_pixel_range(i, k) == depth);
        size_t stride;
        uint8_t *p = heif_image_get_plane2(i, k, &stride);
        assert(p && w > 0 && h > 0 && stride >= (size_t)w*2);
        for (int y = 0; y < h; ++y) {
            const uint16_t *row = (const uint16_t*)(p+y*stride);
            for (int x = 0; x < w; ++x) {
                // Inverse EXIF transform in display coordinates. Lossless
                // native planes must match the input sample by sample.
                int sx = x, sy = y;
                switch (orientation) {
                    case 2: sx=w-1-x; break;
                    case 3: sx=w-1-x; sy=h-1-y; break;
                    case 4: sy=h-1-y; break;
                    case 5: sx=y; sy=x; break;
                    case 6: sx=y; sy=w-1-x; break;
                    case 7: sx=h-1-y; sy=w-1-x; break;
                    case 8: sx=h-1-y; sy=x; break;
                    default: assert(orientation == heif_orientation_normal);
                }
                assert(row[x] == sample(k, sx, sy, depth));
                hash = (hash ^ row[x])*UINT64_C(1099511628211);
            }
        }
        // Decoded and newly allocated planes have the same write-through API.
        uint8_t value = p[0] ^ 0x5a;
        p[0] = value;
        assert(heif_image_get_plane_readonly2(i, k, &stride)[0] == value);
    }
    return hash;
}

static struct Buffer encode(heif_compression_format codec, heif_chroma chroma, int depth,
                            enum Profile mode, heif_orientation orientation) {
    const int hevc = codec == heif_compression_HEVC;
    const int mono = chroma == heif_chroma_planar;
    const heif_colorspace space = mono ? heif_colorspace_monochrome : heif_colorspace_YCbCr;
    const int width = 96, height = 64;
    heif_context *out = heif_context_alloc();
    heif_encoder *encoder = NULL;
    check(heif_context_get_encoder_for_format(out, codec, &encoder));
    check(heif_encoder_set_lossless(encoder, 1));
    if (!mono)
        check(heif_encoder_set_parameter_string(encoder, "chroma", chroma == heif_chroma_422 ? "422" : "444"));
    if (hevc) {
        check(heif_encoder_set_parameter_string(encoder, "x265:frame-threads", "1"));
        check(heif_encoder_set_parameter_string(encoder, "x265:pools", "none"));
    } else {
        check(heif_encoder_set_parameter_integer(encoder, "speed", 6));
        check(heif_encoder_set_parameter_integer(encoder, "threads", 1));
    }
    heif_image *input = NULL;
    check(heif_image_create(width, height, space, chroma, &input));
    for (int k = 0; k < (mono ? 1 : 3); ++k) {
        int w = k && chroma == heif_chroma_422 ? width/2 : width;
        check(heif_image_add_plane(input, k, w, height, depth));
        size_t stride;
        uint8_t *p = heif_image_get_plane2(input, k, &stride);
        assert(p && stride >= (size_t)w*2);
        for (int y = 0; y < height; ++y) {
            uint16_t *row = (uint16_t*)(p+y*stride);
            for (int x = 0; x < w; ++x)
                row[x] = sample(k, x, y, depth);
        }
    }
    heif_encoding_options *o = heif_encoding_options_alloc();
    heif_color_profile_nclx *n = heif_nclx_color_profile_alloc();
    assert(o && n);
    o->image_orientation = orientation;
    attach(input, o, n, mode);
    check(heif_context_encode_image(out, input, encoder, mode == NO_OPTIONS ? NULL : o, NULL));
    heif_image_release(input);
    heif_encoding_options_free(o);
    heif_nclx_color_profile_free(n);
    heif_encoder_release(encoder);
    struct Buffer b = {0};
    heif_writer writer = {1, append};
    check(heif_context_write(out, &writer, &b));
    heif_context_free(out);
    return b;
}

// Optional local length-prefixed fixtures let the other DSO read exactly
// the bytes produced by this client, with no re-encoding.
static FILE *dump, *load;

static void roundtrip(heif_compression_format codec, heif_chroma chroma, int depth,
                      enum Profile mode, heif_orientation orientation) {
    const heif_colorspace space = chroma == heif_chroma_planar
        ? heif_colorspace_monochrome : heif_colorspace_YCbCr;
    printf("%s,%d,%d,%d,%d", codec == heif_compression_HEVC ? "heic" : "avif",
           chroma, depth, mode, orientation);
    struct Buffer b;
    if (load) {
        uint32_t size;
        assert(fread(&size, sizeof(size), 1, load) == 1 && size && size <= 4*1024*1024);
        b = (struct Buffer){malloc(size), size};
        assert(b.data && fread(b.data, 1, b.size, load) == b.size);
    } else {
        b = encode(codec, chroma, depth, mode, orientation);
        if (dump) {
            assert(b.size && b.size <= 4*1024*1024);
            uint32_t size = (uint32_t)b.size;
            assert(fwrite(&size, sizeof(size), 1, dump) == 1);
            assert(fwrite(b.data, 1, b.size, dump) == b.size);
        }
    }
    heif_context *in = heif_context_alloc();
    check(heif_context_read_from_memory_without_copy(in, b.data, b.size, NULL));
    heif_image_handle *h = NULL;
    check(heif_context_get_primary_image_handle(in, &h));
    heif_context_free(in);
    inspect(h);
    heif_decoding_options *d = heif_decoding_options_alloc();
    d->output_image_nclx_profile_passthrough = 1;
    heif_image *decoded = NULL;
    check(heif_decode_image(h, &decoded, heif_colorspace_undefined, heif_chroma_undefined, d));
    heif_decoding_options_free(d);
    heif_image_handle_release(h);
    free(b.data);
    // A missing colr box does not mean the elementary stream should
    // lose the source signal. Check the decoded NCLX independently.
    heif_color_profile_nclx *signal = NULL;
    check(heif_image_get_nclx_color_profile(decoded, &signal));
    assert(signal);
    printf(",%d/%d/%d/%u", signal->color_primaries, signal->transfer_characteristics,
           signal->matrix_coefficients, signal->full_range_flag);
    heif_nclx_color_profile_free(signal);
    assert(heif_image_get_chroma_format(decoded) == chroma);
    assert(heif_image_get_colorspace(decoded) == space);
    printf(",%dx%d,%016" PRIx64 "\n", heif_image_get_primary_width(decoded),
           heif_image_get_primary_height(decoded), hash_pixels(decoded, depth, orientation));
    heif_image_release(decoded);
}

int main(int argc, char **argv) {
    Dl_info info;
    struct stat a, b;
    assert((argc == 2 || argc == 4) && dladdr((void*)heif_context_encode_image, &info));
    if (argc == 4) {
        if (!strcmp(argv[2], "dump")) dump = fopen(argv[3], "wb");
        if (!strcmp(argv[2], "load")) load = fopen(argv[3], "rb");
        assert(dump || load);
    }
    assert(!stat(argv[1], &a) && !stat(info.dli_fname, &b));
    assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
    check(heif_init(NULL));
    orientations();
    const heif_compression_format formats[] = {heif_compression_HEVC, heif_compression_AV1};
    for (int f = 0; f < 2; ++f) {
        roundtrip(formats[f], heif_chroma_planar, 10, NO_OPTIONS, heif_orientation_normal);
        roundtrip(formats[f], heif_chroma_planar, 10, INHERIT, heif_orientation_normal);
        roundtrip(formats[f], heif_chroma_planar, 12, NCLX, heif_orientation_flip_horizontally);
        roundtrip(formats[f], heif_chroma_422, 10, ICC, heif_orientation_normal);
        roundtrip(formats[f], heif_chroma_422, 12, BOTH, heif_orientation_normal);
        roundtrip(formats[f], heif_chroma_444, 10, HIDE_NCLX, heif_orientation_flip_vertically);
        roundtrip(formats[f], heif_chroma_444, 12, HIDE_BOTH_NCLX, heif_orientation_normal);
        for (int r = 1; r <= 8; ++r) roundtrip(formats[f], heif_chroma_444, 10, BOTH, r);
    }
    if (dump) assert(!fclose(dump));
    if (load) {
        assert(fgetc(load) == EOF && !ferror(load));
        assert(!fclose(load));
    }
    heif_deinit();
    return 0;
}
