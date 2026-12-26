// SPDX-License-Identifier: LGPL-3.0-or-later
// One client built with upstream headers, run against either provider.
#define _GNU_SOURCE
#include <libheif/heif.h>
#include <libheif/heif_properties.h>
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>

static void status(const char *name, heif_error e) {
    printf("%s,%d/%d\n", name, e.code, e.subcode);
}

static heif_image *create(int w, int h, heif_colorspace cs, heif_chroma chroma) {
    heif_image *image = NULL;
    assert(!heif_image_create(w, h, cs, chroma, &image).code && image);
    assert(heif_image_get_primary_width(image) == w);
    assert(heif_image_get_primary_height(image) == h);
    return image;
}

static uint8_t *add(heif_image *image, heif_channel channel, int w, int h, int depth) {
    assert(!heif_image_add_plane(image, channel, w, h, depth).code);
    assert(heif_image_has_channel(image, channel));
    assert(heif_image_get_width(image, channel) == w);
    assert(heif_image_get_height(image, channel) == h);
    int bits = heif_image_get_bits_per_pixel(image, channel);
    int range = heif_image_get_bits_per_pixel_range(image, channel);
    assert(bits > 0 && bits % 8 == 0 && range > 0);
    int n;
    size_t stride;
    uint8_t *bytes = heif_image_get_plane(image, channel, &n);
    assert(bytes && ((uintptr_t)bytes % 16) == 0 && n >= w * (bits/8));
    assert(heif_image_get_plane2(image, channel, &stride) == bytes && stride == (size_t)n);
    assert(!heif_image_get_plane(image, channel, NULL));
    assert(!heif_image_get_plane2(image, channel, NULL));
    for (int y = 0; y < h; ++y) {
        for (int x = 0; x < w * (bits/8); ++x) {
            assert(bytes[y*stride+x] == 0);
            bytes[y*stride+x] = (uint8_t)(x*113 + y*31 + channel + 1);
        }
    }
    const uint8_t *view = heif_image_get_plane_readonly2(image, channel, &stride);
    assert(view == bytes && stride == (size_t)n);
    uint64_t hash = UINT64_C(14695981039346656037);
    for (int y = 0; y < h; ++y)
        for (int x = 0; x < w * (bits/8); ++x)
            hash = (hash ^ view[y*stride+x])*UINT64_C(1099511628211);
    printf("plane,%d/%d,%d,%dx%d,%d/%d/%d,%zu,%016" PRIx64 "\n",
           heif_image_get_colorspace(image), heif_image_get_chroma_format(image),
           channel, w, h, depth, bits, range, stride, hash);
    return bytes;
}

static void planes(void) {
    for (int c = heif_chroma_420; c <= heif_chroma_444; ++c) {
        heif_image *i = create(65, 33, heif_colorspace_YCbCr, c);
        int w = c == heif_chroma_444 ? 65 : 33;
        int h = c == heif_chroma_420 ? 17 : 33;
        // Plane insertion order does not determine the logical size.
        uint8_t *first = add(i, heif_channel_Cb, w, h, 8);
        assert(heif_image_get_primary_width(i) == 65);
        status("bad-cr", heif_image_add_plane(i, heif_channel_Cr, w-1, h, 8));
        add(i, heif_channel_Y, 65, 33, 8);
        add(i, heif_channel_Cr, w, h, 8);
        add(i, heif_channel_Alpha, 65, 33, 10);
        size_t stride;
        assert(first == heif_image_get_plane2(i, heif_channel_Cb, &stride));
        assert(first[0] == 2);
        assert(!heif_image_get_plane2(i, heif_channel_R, &stride) && !stride);
        assert(!heif_image_is_premultiplied_alpha(i));
        heif_image_set_premultiplied_alpha(i, -1);
        assert(heif_image_is_premultiplied_alpha(i));
        heif_image_set_premultiplied_alpha(i, 0);
        assert(!heif_image_is_premultiplied_alpha(i));
        assert(!heif_image_has_chroma_location(i));
        for (unsigned k = 0; k <= 6; ++k) {
            assert(!heif_image_set_chroma_location(i, k).code);
            assert(heif_image_has_chroma_location(i));
            assert(heif_image_get_chroma_location(i) == k);
        }
        status("bad-location", heif_image_set_chroma_location(i, 7));
        assert(heif_image_get_chroma_location(i) == 6);
        heif_image_release(i);
    }
    for (int c = 10; c <= 15; ++c) {
        heif_image *i = create(67, 5, heif_colorspace_RGB, c);
        status("separate-alpha", heif_image_add_plane(i, heif_channel_Alpha, 67, 5, 8));
        status("bad-packed-depth", heif_image_add_plane(i, heif_channel_interleaved,
                                                      67, 5, c < 12 ? 10 : 8));
        int depth = c == 10 ? 24 : c == 11 ? 32 : (c & 1) ? 12 : 10;
        add(i, heif_channel_interleaved, 67, 5, depth);
        heif_image_release(i);
    }
    heif_image *rgb = create(511, 65, heif_colorspace_RGB, heif_chroma_planar);
    add(rgb, heif_channel_R, 511, 65, 8);
    add(rgb, heif_channel_G, 511, 65, 8);
    add(rgb, heif_channel_B, 511, 65, 8);
    heif_image_release(rgb);
    const int depths[] = {1, 8, 10, 12, 16, 24, 64, 128};
    for (size_t k = 0; k < sizeof(depths)/sizeof(*depths); ++k) {
        heif_image *i = create(9, 5, heif_colorspace_monochrome, heif_chroma_planar);
        add(i, heif_channel_Y, 9, 5, depths[k]);
        heif_image_release(i);
    }
    heif_image *i = create(9, 5, heif_colorspace_monochrome, heif_chroma_planar);
    status("zero-width", heif_image_add_plane(i, heif_channel_Y, 0, 5, 8));
    status("bad-depth", heif_image_add_plane(i, heif_channel_Y, 9, 5, 129));
    assert(!heif_image_has_channel(i, heif_channel_Y));
    heif_image_release(i);
    status("bad-colorspace", heif_image_create(9, 5, heif_colorspace_RGB, heif_chroma_420, &i));
    assert(!i);
    status("null-create", heif_image_create(9, 5, heif_colorspace_RGB, heif_chroma_444, NULL));
}

static void resize(void) {
    heif_image *i = create(5, 3, heif_colorspace_YCbCr, heif_chroma_420);
    add(i, heif_channel_Y, 5, 3, 10);
    add(i, heif_channel_Cb, 3, 2, 8);
    status("shrink", heif_image_extend_to_size_fill_with_zero(i, 4, 5));
    status("negative", heif_image_extend_padding_to_size(i, 5, -1));
    assert(!heif_image_extend_padding_to_size(i, 181, 141).code);
    assert(heif_image_get_primary_width(i) == 5 && heif_image_get_height(i, heif_channel_Cb) == 2);
    size_t ystride, cstride;
    uint8_t *y = heif_image_get_plane2(i, heif_channel_Y, &ystride);
    uint8_t *c = heif_image_get_plane2(i, heif_channel_Cb, &cstride);
    assert(y && c && ystride >= 362 && cstride >= 91);
    assert(!memcmp(y+2*ystride+8, y+140*ystride+360, 2));
    assert(c[cstride+2] == c[70*cstride+90]);
    assert(!heif_image_extend_to_size_fill_with_zero(i, 179, 139).code);
    assert(heif_image_get_primary_height(i) == 139 && heif_image_get_width(i, heif_channel_Cb) == 90);
    y = heif_image_get_plane2(i, heif_channel_Y, &ystride);
    c = heif_image_get_plane2(i, heif_channel_Cb, &cstride);
    assert(y[2*ystride+8] && !y[2*ystride+10] && !y[138*ystride+357]);
    assert(c[cstride+2] != 128 && c[cstride+3] == 128 && c[69*cstride+89] == 128);
    printf("growth,%zu,%zu,%d,%d\n", ystride, cstride, y[2*ystride+8], c[cstride+2]);
    assert(!heif_image_extend_to_size_fill_with_zero(i, 301, 205).code);
    c = heif_image_get_plane2(i, heif_channel_Cb, &cstride);
    assert(c[102*cstride+150] == 128);
    heif_image_release(i);

    // Alignment slack isn't physical padding. Growing a 512-byte row
    // can reduce the stride by crossing libheif's cache-line boundary.
    i = create(511, 63, heif_colorspace_monochrome, heif_chroma_planar);
    assert(!heif_image_add_plane(i, heif_channel_Y, 511, 63, 8).code);
    assert(!heif_image_extend_to_size_fill_with_zero(i, 513, 63).code);
    assert(heif_image_get_plane2(i, heif_channel_Y, &ystride) && ystride == 528);
    assert(!heif_image_add_plane(i, heif_channel_Alpha, 700, 63, 8).code);
    heif_error e = heif_image_extend_to_size_fill_with_zero(i, 555, 64);
    assert(e.code == heif_error_Usage_error && e.subcode == heif_suberror_Invalid_parameter_value);
    assert(heif_image_get_primary_width(i) == 513);
    heif_image_release(i);
}

static void limits(void) {
    heif_context *ctx = heif_context_alloc();
    heif_security_limits *lim = heif_context_get_security_limits(ctx);
    heif_image *a = create(5, 3, heif_colorspace_monochrome, heif_chroma_planar);
    heif_image *b = create(5, 3, heif_colorspace_monochrome, heif_chroma_planar);
    lim->max_image_size_pixels = 14;
    status("pixels", heif_image_add_plane_safe(a, heif_channel_Y, 5, 3, 8, lim));
    lim->max_image_size_pixels = 15;
    lim->max_memory_block_size = 64*64+14;
    status("block", heif_image_add_plane_safe(a, heif_channel_Y, 5, 3, 8, lim));
    assert(!heif_image_has_channel(a, heif_channel_Y));
    lim->max_memory_block_size++;
    lim->max_total_memory = lim->max_memory_block_size;
    assert(!heif_image_add_plane_safe(a, heif_channel_Y, 5, 3, 8, lim).code);
    heif_security_limits derived = *lim;
    derived.parent = lim;
    status("total", heif_image_add_plane_safe(b, heif_channel_Y, 5, 3, 8, &derived));
    assert(!heif_image_has_channel(b, heif_channel_Y));
    heif_image_release(a);
    assert(!heif_image_add_plane_safe(b, heif_channel_Y, 5, 3, 8, &derived).code);
    heif_image_release(b);
    heif_context_free(ctx);
}

static void profiles(void) {
    heif_image *i = create(5, 3, heif_colorspace_RGB, heif_chroma_444);
    uint8_t icc[] = {17, 0, 3, 4, 5, 95}, raw[sizeof(icc)] = {0};
    heif_color_profile_nclx *p = heif_nclx_color_profile_alloc();
    assert(p);
    p->color_primaries = 9;
    p->transfer_characteristics = 16;
    p->matrix_coefficients = 9;
    p->full_range_flag = 0;
    assert(!heif_image_set_nclx_color_profile(i, p).code);
    heif_nclx_color_profile_free(p);
    p = NULL;
    assert(heif_image_get_color_profile_type(i) == heif_color_profile_type_nclx);
    assert(!heif_image_set_raw_color_profile(i, "rICC", icc, sizeof(icc)).code);
    memset(icc, 0, sizeof(icc));
    status("bad-fourcc", heif_image_set_raw_color_profile(i, "xyz", icc, sizeof(icc)));
    assert(heif_image_get_raw_color_profile_size(i) == sizeof(raw));
    assert(!heif_image_get_raw_color_profile(i, raw).code && raw[0] == 17 && raw[5] == 95);
    assert(!heif_image_get_nclx_color_profile(i, &p).code && p);
    printf("profiles,%08x,%d/%d/%d/%d,%u\n", (unsigned)heif_image_get_color_profile_type(i),
           p->color_primaries, p->transfer_characteristics, p->matrix_coefficients,
           p->full_range_flag, raw[5]);
    heif_nclx_color_profile_free(p);

    heif_content_light_level light = {1000, 247};
    heif_mastering_display_colour_volume display = {{123, 456, 789}, {30, 40, 50},
                                                    15635, 16450, 10000000, 10};
    heif_ambient_viewing_environment ambient = {50000, 1234, 4096};
    heif_image_set_content_light_level(i, &light);
    heif_image_set_mastering_display_colour_volume(i, &display);
    heif_image_set_ambient_viewing_environment(i, &ambient);
    heif_image_set_nominal_diffuse_white_luminance(i, 2030000);
    heif_image_set_pixel_aspect_ratio(i, 4, 3);
    memset(&light, 0, sizeof(light));
    memset(&display, 0, sizeof(display));
    memset(&ambient, 0, sizeof(ambient));
    assert(heif_image_has_content_light_level(i));
    assert(heif_image_has_mastering_display_colour_volume(i));
    assert(heif_image_has_ambient_viewing_environment(i));
    assert(heif_image_has_nominal_diffuse_white_luminance(i));
    heif_image_get_content_light_level(i, &light);
    heif_image_get_mastering_display_colour_volume(i, &display);
    assert(heif_image_get_ambient_viewing_environment(i, &ambient));
    uint32_t x, y;
    heif_image_get_pixel_aspect_ratio(i, &x, &y);
    printf("display,%u/%u,%u/%u,%u/%u,%u,%u/%u\n", light.max_content_light_level,
           light.max_pic_average_light_level, display.display_primaries_y[2],
           display.max_display_mastering_luminance, ambient.ambient_illumination,
           ambient.ambient_light_y, heif_image_get_nominal_diffuse_white_luminance(i), x, y);
    light = (heif_content_light_level){0, 0};
    heif_image_set_content_light_level(i, &light);
    assert(!heif_image_has_content_light_level(i));
    heif_image_release(i);
}

int main(int argc, char **argv) {
    assert(argc == 2);
    Dl_info info;
    struct stat a, b;
    assert(dladdr((void*)heif_image_create, &info) &&
           !stat(argv[1], &a) && !stat(info.dli_fname, &b) &&
           a.st_dev == b.st_dev && a.st_ino == b.st_ino);
    assert(!heif_init(NULL).code);
    planes();
    resize();
    limits();
    profiles();
    heif_deinit();
}
