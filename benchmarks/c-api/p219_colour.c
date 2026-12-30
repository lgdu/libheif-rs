// SPDX-License-Identifier: LGPL-3.0-or-later
// Two visible images, independently addressable display metadata.
#include <libheif/heif.h>
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define OK(call)                                                                                         \
    do {                                                                                                 \
        heif_error e = (call);                                                                           \
        if (e.code) {                                                                                    \
            fprintf(stderr, "line %d %d/%d %s\n", __LINE__, e.code, e.subcode, e.message);               \
            exit(1);                                                                                     \
        }                                                                                                \
    } while (0)

static void make(heif_context *ctx, const char *path, int avif, int edit) {
    heif_encoder *enc = NULL;
    OK(heif_context_get_encoder_for_format(ctx, avif ? heif_compression_AV1 : heif_compression_HEVC,
                                           &enc));
    OK(heif_encoder_set_lossy_quality(enc, 85));
    heif_color_profile_nclx *color = heif_nclx_color_profile_alloc();
    color->color_primaries = 9;
    color->transfer_characteristics = 13;
    color->matrix_coefficients = 1;
    color->full_range_flag = 1;
    heif_encoding_options *opt = heif_encoding_options_alloc();
    opt->output_nclx_profile = color;
    heif_image_handle *saved[2] = {NULL, NULL};
    for (int n = 0; n < 2; n++) {
        heif_image *image = NULL;
        OK(heif_image_create(64, 64, heif_colorspace_YCbCr, heif_chroma_420, &image));
        for (int c = 0; c < 3; c++) {
            const int w = c ? 32 : 64;
            OK(heif_image_add_plane(image, (heif_channel)c, w, w, 8));
            size_t stride;
            uint8_t *p = heif_image_get_plane2(image, (heif_channel)c, &stride);
            assert(p && stride >= (size_t)w);
            for (int y = 0; y < w; y++)
                for (int x = 0; x < w; x++)
                    p[y * stride + x] = 32 + (x * 37 + y * 19 + 71 * c + n * 9) % 192;
        }
        OK(heif_image_set_nclx_color_profile(image, color));
        OK(heif_context_encode_image(ctx, image, enc, opt, &saved[n]));
        heif_image_release(image);
        heif_content_light_level light = {1000 + n, 400 + n};
        heif_mastering_display_colour_volume mastering = {
            {35400, 8500, 6550}, {14600, 39850, 2300}, 15635 + n, 16450 + n, 10000000 + n, 50 + n};
        heif_image_handle_set_content_light_level(saved[n], &light);
        heif_image_handle_set_mastering_display_colour_volume(saved[n], &mastering);
    }
    heif_encoder_release(enc);
    heif_encoding_options_free(opt);
    heif_nclx_color_profile_free(color);
    if (edit) {
        heif_ambient_viewing_environment ambient = {45001, 15635, 16450};
        heif_image_handle_set_ambient_viewing_environment(saved[1], &ambient);
        heif_image_handle_set_nominal_diffuse_white_luminance(saved[1], 2030001);
    }
    for (int i = 0; i < 2; i++)
        heif_image_handle_release(saved[i]);
    OK(heif_context_write_to_file(ctx, path));
}

static void inspect(const heif_image_handle *handle, const heif_image *image) {
    heif_content_light_level c = {0};
    heif_mastering_display_colour_volume m = {0};
    heif_ambient_viewing_environment a = {0};
    heif_color_profile_nclx *color = NULL;
    uint32_t white;
    if (image) {
        heif_image_get_content_light_level(image, &c);
        heif_image_get_mastering_display_colour_volume(image, &m);
        heif_image_get_ambient_viewing_environment(image, &a);
        white = heif_image_get_nominal_diffuse_white_luminance(image);
        OK(heif_image_get_nclx_color_profile(image, &color));
    } else {
        heif_image_handle_get_content_light_level(handle, &c);
        heif_image_handle_get_mastering_display_colour_volume(handle, &m);
        heif_image_handle_get_ambient_viewing_environment(handle, &a);
        white = heif_image_handle_get_nominal_diffuse_white_luminance(handle);
        OK(heif_image_handle_get_nclx_color_profile(handle, &color));
    }
    printf("%d/%d/%d/%d %u/%u %u/%u/%u/%u %u/%u/%u %u ", color->color_primaries,
           color->transfer_characteristics, color->matrix_coefficients, color->full_range_flag,
           c.max_content_light_level, c.max_pic_average_light_level, m.white_point_x, m.white_point_y,
           m.max_display_mastering_luminance, m.min_display_mastering_luminance, a.ambient_illumination,
           a.ambient_light_x, a.ambient_light_y, white);
    heif_nclx_color_profile_free(color);
}

static void probe(heif_context *ctx, const char *file) {
    OK(heif_context_read_from_file(ctx, file, NULL));
    heif_item_id ids[2];
    assert(heif_context_get_number_of_top_level_images(ctx) == 2);
    assert(heif_context_get_list_of_top_level_image_IDs(ctx, ids, 2) == 2);
    for (int i = 0; i < 2; i++) {
        heif_image_handle *h = NULL;
        OK(heif_context_get_image_handle(ctx, ids[i], &h));
        printf("%u ", ids[i]);
        inspect(h, NULL);
        heif_image *image = NULL;
        OK(heif_decode_image(h, &image, heif_colorspace_YCbCr, heif_chroma_420, NULL));
        inspect(NULL, image);
        heif_image_release(image);
        OK(heif_decode_image(h, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
        size_t stride = 0;
        const uint8_t *p = heif_image_get_plane_readonly2(image, heif_channel_interleaved, &stride);
        assert(p && stride >= 192 && heif_image_get_primary_width(image) == 64 &&
               heif_image_get_primary_height(image) == 64);
        uint64_t hash = UINT64_C(14695981039346656037);
        for (int y = 0; y < 64; y++)
            for (int x = 0; x < 192; x++)
                hash = (hash ^ p[y * stride + x]) * UINT64_C(1099511628211);
        printf("%016" PRIx64 "\n", hash);
        heif_image_release(image);
        heif_image_handle_release(h);
    }
}

int main(int argc, char **argv) {
    assert(argc == 3 || argc == 5);
    OK(heif_init(NULL));
    heif_context *ctx = heif_context_alloc();
    if (!strcmp(argv[1], "read"))
        probe(ctx, argv[2]);
    else {
        assert(argc == 5);
        make(ctx, argv[2], !strcmp(argv[3], "avif"), atoi(argv[4]));
    }
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
