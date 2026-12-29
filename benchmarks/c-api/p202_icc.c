// SPDX-License-Identifier: LGPL-3.0-or-later
// Check ICC associations and read every canvas and input by item ID.
#include <libheif/heif.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(e) do { const heif_error err = (e); if (err.code) { \
    fprintf(stderr, "%d: %d/%d %s\n", __LINE__, err.code, err.subcode, err.message); return 1; } } while (0)

int main(int argc, char **argv) {
    if (argc != 6) return 2;
    CHECK(heif_init(NULL));
    heif_context *ctx = heif_context_alloc();
    if (!ctx) return 1;
    CHECK(heif_context_read_from_file(ctx, argv[1], NULL));
    if (heif_context_get_number_of_top_level_images(ctx) != 1) return 1;
    for (heif_item_id id = 1; id <= 4; ++id) {
        heif_image_handle *handle = NULL;
        CHECK(heif_context_get_image_handle(ctx, id, &handle));
        const int w = id == 1 ? 67 : 64, h = id == 1 ? 66 : 64;
        if (heif_image_handle_get_width(handle) != w || heif_image_handle_get_height(handle) != h ||
            heif_image_handle_get_item_id(handle) != id ||
            heif_image_handle_is_primary_image(handle) != (id == 1) ||
            heif_image_handle_has_alpha_channel(handle) != (id >= 3) ||
            heif_image_handle_is_premultiplied_alpha(handle) != (id == 3)) return 1;
        const size_t size = heif_image_handle_get_raw_color_profile_size(handle);
        if (!size || size > 4096) return 1;
        uint8_t raw[4096], expected[4096];
        CHECK(heif_image_handle_get_raw_color_profile(handle, raw));
        FILE *profile = fopen(argv[id + 1], "rb");
        if (!profile || fread(expected, 1, sizeof(expected), profile) != size ||
            fgetc(profile) != EOF || ferror(profile) || memcmp(raw, expected, size)) return 1;
        fclose(profile);
        heif_color_profile_nclx *nclx = NULL;
        const heif_error error = heif_image_handle_get_nclx_color_profile(handle, &nclx);
        if (id < 3) {
            if (error.code != heif_error_Color_profile_does_not_exist) return 1;
        } else {
            if (error.code || !nclx || nclx->color_primaries != 1 ||
                nclx->transfer_characteristics != 2 || nclx->matrix_coefficients != 0 ||
                !nclx->full_range_flag) return 1;
            heif_nclx_color_profile_free(nclx);
        }
        heif_image *image = NULL;
        CHECK(heif_decode_image(handle, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, NULL));
        int stride = 0;
        const uint8_t *data = heif_image_get_plane_readonly(image, heif_channel_interleaved, &stride);
        if (!data || stride < 4 * w || heif_image_get_primary_width(image) != w ||
            heif_image_get_primary_height(image) != h) return 1;
        for (int y = 0; y < h; ++y) {
            if (fwrite(data + (size_t)y * stride, 4, w, stdout) != (size_t)w) return 1;
        }
        heif_image_release(image);
        heif_image_handle_release(handle);
    }
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
