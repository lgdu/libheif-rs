// SPDX-License-Identifier: LGPL-3.0-or-later
// One executable, two DSOs. Write a distinct ramp to each channel, then
// verify every visible sample, including the upper bits of 16-bit words.
#include "author.h"

enum { W = 64, H = 64 };

static uint16_t sample(int x, int y, int c, int bits) {
    return (uint16_t)((x * 937u + y * 457u + c * 2897u) & ((1u << bits) - 1));
}

static void encode(heif_context *ctx, const char *path, int format, int bits, int mono) {
    heif_encoder *encoder = NULL;
    heif_image *img = NULL;
    OK(heif_context_get_encoder_for_format(ctx, format, &encoder));
    OK(heif_encoder_set_lossless(encoder, 1));
    OK(heif_image_create(W, H, mono ? heif_colorspace_monochrome : heif_colorspace_YCbCr,
                         mono ? heif_chroma_monochrome : heif_chroma_444, &img));
    for (int c = 0; c < (mono ? 1 : 3); c++) {
        OK(heif_image_add_plane(img, c, W, H, bits));
        size_t stride;
        uint8_t *plane = heif_image_get_plane2(img, c, &stride);
        assert(plane && stride >= W * (bits > 8 ? 2u : 1u));
        for (int y = 0; y < H; y++) {
            uint8_t *row = plane + y * stride;
            for (int x = 0; x < W; x++) {
                const uint16_t value = sample(x, y, c, bits);
                if (bits > 8) memcpy(row + x * 2, &value, 2);
                else row[x] = (uint8_t)value;
            }
        }
    }
    heif_encoding_options *options = heif_encoding_options_alloc();
    options->macOS_compatibility_workaround_no_nclx_profile = 1;
    heif_image_handle *h = NULL;
    OK(heif_context_encode_image(ctx, img, encoder, options, &h));
    assert(h && heif_image_handle_get_width(h) == W && heif_image_handle_get_height(h) == H);
    OK(heif_context_write_to_file(ctx, path));
    heif_image_handle_release(h);
    heif_encoding_options_free(options);
    heif_image_release(img);
    heif_encoder_release(encoder);
}

static void decode(heif_context *ctx, const char *path, const char *decoder, int bits, int mono) {
    heif_image_handle *h = NULL;
    heif_image *img = NULL;
    OK(heif_context_read_from_file(ctx, path, NULL));
    OK(heif_context_get_primary_image_handle(ctx, &h));
    assert(heif_image_handle_get_luma_bits_per_pixel(h) == bits);
    heif_decoding_options *options = heif_decoding_options_alloc();
    options->decoder_id = decoder;
    OK(heif_decode_image(h, &img, mono ? heif_colorspace_monochrome : heif_colorspace_YCbCr,
                         mono ? heif_chroma_monochrome : heif_chroma_444, options));
    for (int c = 0; c < (mono ? 1 : 3); c++) {
        assert(heif_image_get_bits_per_pixel_range(img, c) == bits);
        assert(heif_image_get_width(img, c) == W && heif_image_get_height(img, c) == H);
        size_t stride;
        const uint8_t *plane = heif_image_get_plane_readonly2(img, c, &stride);
        assert(plane && stride >= W * (bits > 8 ? 2u : 1u));
        for (int y = 0; y < H; y++) {
            const uint8_t *row = plane + y * stride;
            for (int x = 0; x < W; x++) {
                uint16_t actual;
                if (bits > 8) memcpy(&actual, row + x * 2, 2);
                else actual = row[x];
                assert(actual == sample(x, y, c, bits));
            }
        }
    }
    heif_image_release(img);
    if (!mono && bits == 8) {
        img = NULL;
        OK(heif_decode_image(h, &img, heif_colorspace_RGB, heif_chroma_444, options));
        assert(heif_image_get_primary_width(img) == W && heif_image_get_primary_height(img) == H);
        for (int c = heif_channel_R; c <= heif_channel_B; c++) {
            assert(heif_image_get_bits_per_pixel_range(img, c) == 8);
        }
        heif_image_release(img);
    }
    heif_decoding_options_free(options);
    heif_image_handle_release(h);
}

int main(int argc, char **argv) {
    assert(argc == 7);
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    int bits = atoi(argv[5]), mono = atoi(argv[6]);
    assert(bits == 8 || bits == 10 || bits == 12 || bits == 16);
    if (!strcmp(argv[2], "write")) encode(ctx, argv[3], atoi(argv[4]), bits, mono);
    else decode(ctx, argv[3], argv[4], bits, mono);
    heif_context_free(ctx);
    heif_deinit();
}
