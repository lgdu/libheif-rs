// SPDX-License-Identifier: LGPL-3.0-or-later
#include "pictures.h"

static void write_sample(const char *codec, const char *path, int mono, int value, char **cicp) {
    heif_context *c = heif_context_alloc();
    heif_encoder *e = encoder(c, codec);
    heif_image *img = raster(64, 64, mono ? heif_chroma_monochrome : heif_chroma_420, 10, 0, 1);
    heif_encoding_options *o = heif_encoding_options_alloc();
    heif_color_profile_nclx *p = heif_nclx_color_profile_alloc();
    p->color_primaries = (heif_color_primaries)1;
    p->transfer_characteristics = (heif_transfer_characteristics)13;
    p->matrix_coefficients = (heif_matrix_coefficients)6;
    p->full_range_flag = !mono || value;
    if (cicp) {
        p->color_primaries = (heif_color_primaries)atoi(cicp[0]);
        p->transfer_characteristics = (heif_transfer_characteristics)atoi(cicp[1]);
        p->matrix_coefficients = (heif_matrix_coefficients)atoi(cicp[2]);
        p->full_range_flag = atoi(cicp[3]);
    }
    OK(heif_image_set_nclx_color_profile(img, p));
    o->output_nclx_profile = p;
    for (int k = 0; k < (mono ? 1 : 3); ++k) {
        size_t stride;
        uint8_t *base = heif_image_get_plane2(img, (heif_channel)k, &stride);
        int n = k ? 32 : 64;
        assert(base && stride >= (size_t)(2 * n));
        for (int y = 0; y < n; ++y)
            for (int x = 0; x < n; ++x) {
                uint16_t v = k      ? (((x + y + k) % 7 == 1) ? 896 : 128)
                             : mono ? (value ? (x * 1023 + 31) / 63 : 64 + (x * 876 + 31) / 63)
                                    : 512;
                memcpy(base + y * stride + 2 * x, &v, 2);
            }
    }
    if (!mono && !cicp) {
        OK(heif_image_set_chroma_location(img, value));
        assert(heif_image_has_chroma_location(img) && heif_image_get_chroma_location(img) == value);
    }
    heif_image_handle *h = NULL;
    OK(heif_context_encode_image(c, img, e, o, &h));
    OK(heif_context_write_to_file(c, path));
    heif_image_handle_release(h);
    heif_image_release(img);
    heif_encoding_options_free(o);
    heif_nclx_color_profile_free(p);
    heif_encoder_release(e);
    heif_context_free(c);
}

static void profile(const heif_color_profile_nclx *p, heif_error e) {
    printf(",%d/%d", e.code, e.subcode);
    if (!e.code)
        printf(".%d.%d.%d.%d", p->color_primaries, p->transfer_characteristics, p->matrix_coefficients,
               p->full_range_flag);
}
static void inspect(const char *path, int space, int chroma, int passthrough) {
    heif_context *c = heif_context_alloc();
    heif_context_set_max_decoding_threads(c, 0);
    OK(heif_context_read_from_file(c, path, NULL));
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(c, &h));
    heif_color_profile_nclx *p = NULL;
    heif_error e = heif_image_handle_get_nclx_color_profile(h, &p);
    printf("%d", heif_image_handle_get_luma_bits_per_pixel(h));
    profile(p, e);
    if (p)
        heif_nclx_color_profile_free(p);
    p = NULL;
    heif_image *img = NULL;
    heif_decoding_options *o = heif_decoding_options_alloc();
    o->num_codec_threads = 1;
    o->output_image_nclx_profile_passthrough = passthrough;
    e = heif_decode_image(h, &img, (heif_colorspace)space, (heif_chroma)chroma, o);
    printf(",%d/%d", e.code, e.subcode);
    if (!e.code) {
        e = heif_image_get_nclx_color_profile(img, &p);
        profile(p, e);
        if (p)
            heif_nclx_color_profile_free(p);
        printf(",%d,%d,%d,%d", heif_image_get_colorspace(img), heif_image_get_chroma_format(img),
               heif_image_has_chroma_location(img), heif_image_get_chroma_location(img));
        FILE *f = fopen("signal.raw", "wb");
        assert(f);
        for (int k = 0; k <= 10; ++k) {
            if (!heif_image_has_channel(img, (heif_channel)k))
                continue;
            size_t stride;
            const uint8_t *ptr = heif_image_get_plane_readonly2(img, k, &stride);
            int w = heif_image_get_width(img, k), height = heif_image_get_height(img, k);
            size_t size = (size_t)w * (heif_image_get_bits_per_pixel(img, k) / 8);
            assert(ptr && stride >= size && size);
            printf(",%d.%d.%d.%d", k, w, height, heif_image_get_bits_per_pixel_range(img, k));
            for (int y = 0; y < height; ++y)
                assert(fwrite(ptr + stride * y, 1, size, f) == size);
        }
        assert(!fclose(f));
        heif_image_release(img);
    }
    putchar('\n');
    heif_decoding_options_free(o);
    heif_image_handle_release(h);
    heif_context_free(c);
}

int main(int argc, char **argv) {
    assert(argc == 6 || argc == 7 || argc == 10);
    init(argv[1]);
    if (!strcmp(argv[2], "read")) {
        assert(argc == 7);
        inspect(argv[3], atoi(argv[4]), atoi(argv[5]), atoi(argv[6]));
    } else
        write_sample(argv[2], argv[3], atoi(argv[4]), atoi(argv[5]), argc == 10 ? argv + 6 : NULL);
    heif_deinit();
}
