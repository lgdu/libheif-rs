// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile once with the original headers. Both writers feed both readers.
#include "../author.h"
#include <libheif/heif_sequences.h>

static const heif_channel channels[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha};

static uint32_t scale = 1000, first = 40, step = 1;

static uint32_t duration(int n, int control) {
    return control ? scale : first + n * step;
}

static int size_for(int i) {
    return i == 0 || i == 3 ? 64 : 32;
}

static heif_image *frame(int n, int control) {
    heif_image *im = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_YCbCr, heif_chroma_420, &im));
    for (int i = 0; i < 4; ++i) {
        int side = size_for(i);
        OK(heif_image_add_plane(im, channels[i], side, side, 8));
        size_t stride;
        uint8_t *p = heif_image_get_plane2(im, channels[i], &stride);
        assert(p && stride >= (size_t)side);
        for (int y = 0; y < side; ++y)
            for (int x = 0; x < side; ++x)
                p[y * stride + x] = (uint8_t)(x * (3+i) + y * (7-i) + i * 19 + n * (53+i));
    }
    heif_image_set_duration(im, duration(n, control));
    return im;
}

static void encode(heif_context *c, const char *path, int avif, int quality, int alpha, int lossless, int control) {
    heif_encoder *encoder = NULL;
    OK(heif_context_get_encoder_for_format(c, avif ? heif_compression_AV1 : heif_compression_HEVC, &encoder));
    OK(heif_encoder_set_lossy_quality(encoder, quality));
    if (alpha >= 0)
        OK(heif_encoder_set_parameter_integer(encoder, "alpha-quality", alpha));
    if (lossless == 1)
        OK(heif_encoder_set_parameter_boolean(encoder, "lossless-alpha", 1));
    if (lossless == 2)
        OK(heif_encoder_set_lossless(encoder, 1));
    if (lossless == 3) {
        OK(heif_encoder_set_parameter_boolean(encoder, "lossless-alpha", 1));
        OK(heif_encoder_set_parameter_boolean(encoder, "lossless-alpha", 0));
    }

    if (lossless == 4) {
        OK(heif_encoder_set_parameter_integer(encoder, "alpha-min-q", 45));
        OK(heif_encoder_set_parameter_integer(encoder, "alpha-max-q", 45));
    }
    if (lossless == 5) {
        OK(heif_encoder_set_parameter_integer(encoder, "min-q", 10));
        OK(heif_encoder_set_parameter_integer(encoder, "max-q", 10));
    }
    heif_track *track = NULL;
    heif_track_options *to = heif_track_options_alloc();
    // 1.23.7 passes duration/timescale as the codec frame rate. Feed its
    // encoder 1000/40 in a separate control, never the actual time check.
    heif_track_options_set_timescale(to, control ? first : scale);
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->save_alpha_channel = 1;
    so->gop_structure = heif_sequence_gop_structure_intra_only;
    OK(heif_context_add_visual_sequence_track(c, 64, 64, heif_track_type_image_sequence, to, so, &track));
    for (int i = 0; i < 3; ++i) {
        heif_image *im = frame(i, control);
        OK(heif_track_encode_sequence_image(track, im, encoder, so));
        heif_image_release(im);
    }
    OK(heif_track_encode_end_of_sequence(track, encoder));
    OK(heif_context_write_to_file(c, path));
    heif_track_release(track);
    heif_sequence_encoding_options_release(so);
    heif_track_options_release(to);
    heif_encoder_release(encoder);
}

static void decode(heif_context *c, const char *path, int control) {
    OK(heif_context_read_from_file(c, path, NULL));
    assert(heif_context_number_of_sequence_tracks(c) == 2);
    heif_track *t = heif_context_get_track(c, 0);
    assert(t && heif_track_get_timescale(t) == (control ? first : scale) && heif_track_has_alpha_channel(t));
    heif_image *im = NULL;
    for (int n = 0; n < 3; ++n) {
        OK(heif_track_decode_next_image(t, &im, heif_colorspace_undefined, heif_chroma_undefined, NULL));
        assert(heif_image_get_duration(im) == duration(n, control));
        for (int i = 0; i < 4; ++i) {
            int side = size_for(i);
            assert(heif_image_get_bits_per_pixel_range(im, channels[i]) == 8);
            assert(heif_image_get_width(im, channels[i]) == side && heif_image_get_height(im, channels[i]) == side);
            size_t stride;
            const uint8_t *p = heif_image_get_plane_readonly2(im, channels[i], &stride);
            assert(p && stride >= (size_t)side);
            for (int y = 0; y < side; ++y)
                assert(fwrite(p + y * stride, 1, side, stdout) == (size_t)side);
        }
        heif_image_release(im);
        im = NULL;
    }
    heif_error end = heif_track_decode_next_image(t, &im, heif_colorspace_undefined, heif_chroma_undefined, NULL);
    assert(end.code == heif_error_End_of_sequence && !im);
    heif_track_release(t);
}

int main(int argc, char **argv) {
    if (argc == 7 || argc == 11) {
        argc -= 3;
        scale = (uint32_t)atoi(argv[argc]);
        first = (uint32_t)atoi(argv[argc+1]);
        step = (uint32_t)atoi(argv[argc+2]);
        assert(scale && first);
    }
    assert(argc == 4 || argc == 8);
    int control = atoi(argv[3]);
    init(argv[1]);
    heif_context *c = heif_context_alloc();
    if (argc == 4)
        decode(c, argv[2], control);
    else
        encode(c, argv[2], atoi(argv[4]), atoi(argv[5]), atoi(argv[6]), atoi(argv[7]), control);
    heif_context_free(c);
    heif_deinit();
    return 0;
}
