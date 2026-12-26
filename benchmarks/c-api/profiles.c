// SPDX-License-Identifier: LGPL-3.0-or-later
// Compare the colr box on a handle with the tags on an independent image.
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <libheif/heif.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static uint64_t digest(const void *data, size_t size) {
    const unsigned char *s = data;
    uint64_t hash = UINT64_C(14695981039346656037);
    for (size_t i = 0; i < size; ++i) hash = (hash ^ s[i]) * UINT64_C(1099511628211);
    return hash;
}

static void profile(const heif_image_handle *h, const heif_image *image) {
    size_t n = h ? heif_image_handle_get_raw_color_profile_size(h) : heif_image_get_raw_color_profile_size(image);
    heif_color_profile_type type = h ? heif_image_handle_get_color_profile_type(h) : heif_image_get_color_profile_type(image);
    unsigned char *data = calloc(n + 1, 1);
    assert(data);
    data[n] = 77;
    heif_error raw = h ? heif_image_handle_get_raw_color_profile(h, data) : heif_image_get_raw_color_profile(image, data);
    assert(data[n] == 77);
    heif_color_profile_nclx *c = NULL;
    heif_error e = h ? heif_image_handle_get_nclx_color_profile(h, &c) : heif_image_get_nclx_color_profile(image, &c);
    heif_error missing = h ? heif_image_handle_get_nclx_color_profile(h, NULL) : heif_image_get_nclx_color_profile(image, NULL);
    assert(missing.code == 5 && missing.subcode == 2001);
    missing = h ? heif_image_handle_get_raw_color_profile(h, NULL) : heif_image_get_raw_color_profile(image, NULL);
    assert(missing.code == 5 && missing.subcode == 2001);
    printf("%s-profile,%08x,%zu,%d/%d,%016" PRIx64 ",%d/%d", h ? "handle" : "image",
           type, n, raw.code, raw.subcode, digest(data, n), e.code, e.subcode);
    free(data);
    if (e.code) {
        assert(!c);
    } else {
        assert(c);
        const float xy[] = {c->color_primary_red_x, c->color_primary_red_y, c->color_primary_green_x, c->color_primary_green_y,
                            c->color_primary_blue_x, c->color_primary_blue_y, c->color_primary_white_x, c->color_primary_white_y};
        printf(",%u,%u/%u/%u/%u,%016" PRIx64, c->version, c->color_primaries,
               c->transfer_characteristics, c->matrix_coefficients, c->full_range_flag, digest(xy, sizeof(xy)));
        heif_nclx_color_profile_free(c);
    }
    putchar('\n');
}

static void hdr(const heif_image_handle *h, const heif_image *image) {
    heif_content_light_level clli = {0};
    heif_mastering_display_colour_volume mdcv = {0};
    heif_decoded_mastering_display_colour_volume decoded = {0};
    heif_ambient_viewing_environment amve = {0};
    uint32_t x = 0, y = 0;
    int pasp = -1;
    int c = h ? heif_image_handle_has_content_light_level(h) : heif_image_has_content_light_level(image);
    int m = h ? heif_image_handle_has_mastering_display_colour_volume(h) : heif_image_has_mastering_display_colour_volume(image);
    int a = h ? heif_image_handle_has_ambient_viewing_environment(h) : heif_image_has_ambient_viewing_environment(image);
    int w = h ? heif_image_handle_has_nominal_diffuse_white_luminance(h) : heif_image_has_nominal_diffuse_white_luminance(image);
    uint32_t white = h ? heif_image_handle_get_nominal_diffuse_white_luminance(h) : heif_image_get_nominal_diffuse_white_luminance(image);
    if (h) {
        pasp = heif_image_handle_get_pixel_aspect_ratio(h, &x, &y);
        assert(heif_image_handle_get_content_light_level(h, &clli) == c);
        assert(heif_image_handle_get_mastering_display_colour_volume(h, &mdcv) == m);
        assert(heif_image_handle_get_ambient_viewing_environment(h, &amve) == a);
    } else {
        heif_image_get_pixel_aspect_ratio(image, &x, &y);
        heif_image_get_content_light_level(image, &clli);
        if (m) heif_image_get_mastering_display_colour_volume(image, &mdcv);
        assert(heif_image_get_ambient_viewing_environment(image, &amve) == a);
    }
    assert(!heif_mastering_display_colour_volume_decode(&mdcv, &decoded).code);
    printf("%s-hdr,%d,%u/%u,%d,%u/%u,%d,%016" PRIx64 ",%016" PRIx64 ",%d,%u/%u/%u,%d,%u\n",
           h ? "handle" : "image", pasp, x, y, c, clli.max_content_light_level, clli.max_pic_average_light_level,
           m, digest(&mdcv, sizeof(mdcv)), digest(&decoded, sizeof(decoded)),
           a, amve.ambient_illumination, amve.ambient_light_x, amve.ambient_light_y, w, white);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    Dl_info info;
    struct stat a, b;
    assert(dladdr((void *)heif_image_handle_get_nclx_color_profile, &info) && info.dli_fname);
    assert(!stat(info.dli_fname, &a) && !stat(argv[1], &b));
    assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
    assert(!heif_init(NULL).code);
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_context_set_max_decoding_threads(ctx, 0);
    heif_image_handle *h = NULL;
    heif_error e = heif_context_read_from_file(ctx, argv[2], NULL);
    if (!e.code) e = heif_context_get_primary_image_handle(ctx, &h);
    heif_context_free(ctx);
    printf("read,%d/%d\n", e.code, e.subcode);
    if (e.code) {
        puts("handle-profile,skipped\nhandle-hdr,skipped\nimage-profile,skipped\nimage-hdr,skipped");
    } else {
        profile(h, NULL);
        hdr(h, NULL);
        heif_image *image = NULL;
        heif_decoding_options *o = heif_decoding_options_alloc();
        assert(o);
        o->num_codec_threads = 1;
        heif_color_profile_nclx *target = heif_nclx_color_profile_alloc();
        assert(target);
        heif_colorspace space = heif_colorspace_undefined;
        heif_chroma chroma = heif_chroma_undefined;
        const char *mode = getenv("HEIF_PROFILE_MODE");
        if (mode && !strcmp(mode, "rgb")) {
            space = heif_colorspace_RGB;
            chroma = heif_chroma_interleaved_RGB;
        } else if (mode && !strcmp(mode, "passthrough")) {
            o->output_image_nclx_profile_passthrough = 1;
        } else if (mode && !strcmp(mode, "explicit")) {
            target->color_primaries = heif_color_primaries_ITU_R_BT_2020_2_and_2100_0;
            target->matrix_coefficients = heif_matrix_coefficients_ITU_R_BT_2020_2_non_constant_luminance;
            target->full_range_flag = 0;
            o->output_image_nclx_profile = target;
        } else {
            assert(!mode || !strcmp(mode, "native"));
        }
        e = heif_decode_image(h, &image, space, chroma, o);
        heif_image_handle_release(h);
        heif_nclx_color_profile_free(target);
        heif_decoding_options_free(o);
        if (!e.code) {
            profile(NULL, image);
            hdr(NULL, image);
            heif_image_release(image);
        } else {
            printf("image-profile,decode,%d/%d\nimage-hdr,skipped\n", e.code, e.subcode);
        }
    }
    heif_deinit();
    return 0;
}
