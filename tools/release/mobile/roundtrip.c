// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise the actual AV1 encoder and decoder in the installed SDK.
#include <libheif/heif.h>
#include <stdint.h>
#include <stdio.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "failed at %d: %s\n", __LINE__, #x); goto end; } } while (0)
#define OK(x) CHECK((x).code == heif_error_Ok)

int main(int argc, char **argv) {
    int status = 1;
    heif_context *writer = NULL, *reader = NULL;
    heif_image *input = NULL, *decoded = NULL;
    heif_image_handle *handle = NULL;
    heif_encoder *enc = NULL;
    heif_encoding_options *options = NULL;
    int stride = 0;
    if (argc != 2 || heif_init(NULL).code) return 1;
    CHECK(heif_have_decoder_for_format(heif_compression_HEVC));
    CHECK(heif_have_decoder_for_format(heif_compression_AV1));
    CHECK(heif_have_encoder_for_format(heif_compression_AV1));
    CHECK(!heif_have_encoder_for_format(heif_compression_HEVC));
    CHECK((writer = heif_context_alloc()));
    OK(heif_context_get_encoder_for_format(writer, heif_compression_AV1, &enc));
    OK(heif_encoder_set_lossy_quality(enc, 90));
    OK(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &input));
    OK(heif_image_add_plane(input, heif_channel_interleaved, 64, 64, 8));
    uint8_t *p = heif_image_get_plane(input, heif_channel_interleaved, &stride);
    CHECK(p && stride >= 192);
    for (int y=0; y<64; ++y) {
        for (int x=0; x<64; ++x) {
            uint8_t *rgb = p + y*stride + 3*x;
            rgb[0] = x*4; rgb[1] = y*4; rgb[2] = 120;
        }
    }
    CHECK((options = heif_encoding_options_alloc()));
    options->color_conversion_options.preferred_chroma_downsampling_algorithm =
        heif_chroma_downsampling_sharp_yuv;
    options->color_conversion_options.only_use_preferred_chroma_algorithm = 1;
    OK(heif_context_encode_image(writer, input, enc, options, NULL));
    OK(heif_context_write_to_file(writer, argv[1]));
    CHECK((reader = heif_context_alloc()));
    OK(heif_context_read_from_file(reader, argv[1], NULL));
    OK(heif_context_get_primary_image_handle(reader, &handle));
    OK(heif_decode_image(handle, &decoded, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
    CHECK(heif_image_get_primary_width(decoded)==64 && heif_image_get_primary_height(decoded)==64);
    const uint8_t *out = heif_image_get_plane_readonly(decoded, heif_channel_interleaved, &stride);
    CHECK(out && stride >= 192);
    unsigned error = 0;
    for (int y=0; y<64; ++y) for (int x=0; x<64; ++x) {
        const uint8_t *rgb = out + y*stride + x*3;
        int dr = rgb[0]-4*x, dg = rgb[1]-4*y, db = rgb[2]-120;
        error += dr*dr + dg*dg + db*db;
    }
    CHECK(error < 64*64*3*64);
    printf("AVIF+SharpYUV 64x64 squared error %u\n", error);
    status = 0;
end:
    if (decoded) heif_image_release(decoded);
    if (handle) heif_image_handle_release(handle);
    if (reader) heif_context_free(reader);
    if (options) heif_encoding_options_free(options);
    if (input) heif_image_release(input);
    if (enc) heif_encoder_release(enc);
    if (writer) heif_context_free(writer);
    heif_deinit();
    return status;
}
