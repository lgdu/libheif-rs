// SPDX-License-Identifier: LGPL-3.0-or-later
#include "../author.h"
#include <libheif/heif_components.h>

static void sample(heif_image *im) {
    uint32_t used = heif_image_get_number_of_used_components(im), ids[16];
    assert(used > 0 && used <= 16);
    heif_image_get_used_component_ids(im, ids);
    uint32_t id = 0;
    for (uint32_t i = 0; i < used; i++)
        if (heif_image_get_component_type(im, ids[i]) == 11)
            id = ids[i];
    assert(id);
    const uint32_t w = heif_image_get_component_width(im, id), h = heif_image_get_component_height(im, id);
    size_t stride;
    const uint16_t *plane = heif_image_get_component_uint16_readonly(im, id, &stride);
    assert(plane && stride >= w);
    printf(",%u,%u,", w, h);
    for (uint32_t y = 0; y < h; y++)
        for (uint32_t x = 0; x < w; x++)
            printf("%u ", plane[y * stride + x]);
    uint16_t pw = 0, ph = 0;
    printf(",");
    if (heif_image_get_bayer_pattern_size(im, id, &pw, &ph)) {
        heif_bayer_pattern_pixel pattern[4];
        assert(pw == 2 && ph == 2);
        OK(heif_image_get_bayer_pattern(im, id, pattern));
        for (int j = 0; j < 4; j++)
            printf("%u:%g ", heif_image_get_component_type(im, pattern[j].component_id),
                   pattern[j].component_gain);
    }
    uint32_t n, nr, nc, np;
    int applied;
    if (heif_image_get_number_of_sensor_bad_pixels_maps(im)) {
        heif_bad_pixel bad[8];
        uint32_t r[4], c[4];
        OK(heif_image_get_sensor_bad_pixels_map_info(im, 0, &n, &applied, &nr, &nc, &np));
        assert(!n && applied && nr <= 4 && nc <= 4 && np <= 8);
        OK(heif_image_get_sensor_bad_pixels_map_data(im, 0, NULL, r, c, bad));
        printf(",");
        for (uint32_t i = 0; i < nr; i++)
            printf("%u ", r[i]);
        printf(",");
        for (uint32_t i = 0; i < nc; i++)
            printf("%u ", c[i]);
        printf(",");
        for (uint32_t i = 0; i < np; i++)
            printf("%u:%u ", bad[i].row, bad[i].column);
    } else
        printf(",-,-,-");
    if (heif_image_get_number_of_sensor_nucs(im)) {
        float g[192], offset[192];
        uint32_t a, b;
        OK(heif_image_get_sensor_nuc_info(im, 0, &n, &applied, &a, &b));
        assert(!n && !applied && a <= 16 && b <= 16 && a * b <= 192);
        OK(heif_image_get_sensor_nuc_data(im, 0, NULL, g, offset));
        printf(",%u,%u,", a, b);
        for (uint32_t i = 0; i < a * b; i++)
            printf("%g:%g ", g[i], offset[i]);
    } else
        printf(",0,0,-");
}
static void rewrite(heif_image *im, const char *path) {
    heif_context *out = heif_context_alloc();
    heif_encoder *encoder = NULL;
    OK(heif_context_get_encoder_for_format(out, heif_compression_uncompressed, &encoder));
    OK(heif_encoder_set_parameter(encoder, "libheif-rs:preserve-capture", "true"));
    heif_image_handle *handle = NULL;
    OK(heif_context_encode_image(out, im, encoder, NULL, &handle));
    OK(heif_context_write_to_file(out, path));
    heif_image_handle_release(handle);
    heif_encoder_release(encoder);
    heif_context_free(out);
}
static void probe(char **args) {
    heif_context *ctx = heif_context_alloc();
    heif_image_handle *h = NULL;
    heif_image *im = NULL;
    heif_decoding_options *opt = heif_decoding_options_alloc();
    int mode = atoi(args[1]);
    opt->ignore_transformations = mode != 0;
    heif_error e = heif_context_read_from_file(ctx, args[0], NULL);
    if (!e.code)
        e = heif_context_get_primary_image_handle(ctx, &h);
    if (!e.code) {
        int x = atoi(args[2]), y = atoi(args[3]);
        e = x < 0 ? heif_decode_image(h, &im, heif_colorspace_undefined, heif_chroma_undefined, opt)
                  : heif_image_handle_decode_image_tile(h, &im, heif_colorspace_undefined,
                                                        heif_chroma_undefined, opt, x, y);
    }
    if (!e.code && mode == 2)
        e = heif_image_crop(im, 1, 0, 1, 0);
    if (!e.code && args[4])
        rewrite(im, args[4]);
    printf("%d/%d", e.code, e.subcode);
    if (!e.code)
        sample(im);
    puts("");
    if (im)
        heif_image_release(im);
    if (h)
        heif_image_handle_release(h);
    heif_decoding_options_free(opt);
    heif_context_free(ctx);
}
int main(int argc, char **argv) {
    assert(argc == 6 || argc == 7);
    init(argv[1]);
    probe(argv + 2);
    heif_deinit();
}
