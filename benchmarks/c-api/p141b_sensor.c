// SPDX-License-Identifier: LGPL-3.0-or-later
// Run the same executable against the Rust and reference DSOs.
#include "sensor_fixture.h"

static const char flag[] = "libheif-rs:preserve-capture";

static heif_image *load(const char *file, int incompatible, int packed) {
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, file, NULL));
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    heif_item_id id;
    OK(heif_context_get_primary_image_ID(ctx, &id));
    const uint32_t kinds[] = {TAG("cmpd"), TAG("splz"), TAG("sbpm"), TAG("snuc")};
    const int count[] = {1, 2, 1, 1};
    for (unsigned i = 0; i < 4; ++i) {
        int n = heif_item_get_properties_of_type(ctx, id, (heif_item_property_type)kinds[i], NULL, 0);
        assert(n == count[i]);
    }
    heif_image *im = NULL;
    OK(heif_decode_image(h, &im, incompatible ? heif_colorspace_YCbCr : heif_colorspace_RGB,
                         packed ? heif_chroma_interleaved_RGB : heif_chroma_444, NULL));
    heif_image_handle_release(h);
    heif_context_free(ctx);
    assert(heif_image_get_primary_width(im) == 64 && heif_image_get_primary_height(im) == 64);
    return im;
}

static void save(const heif_image *im, const char *fmt, const char *file, int preserve, int reject) {
    heif_context *ctx = heif_context_alloc();
    heif_encoder *enc = NULL;
    heif_compression_format codec = !strcmp(fmt, "avif") ? heif_compression_AV1
                                    : !strcmp(fmt, "heic") ? heif_compression_HEVC
                                                           : heif_compression_uncompressed;
    OK(heif_context_get_encoder_for_format(ctx, codec, &enc));
    if (codec == heif_compression_HEVC)
        OK(heif_encoder_set_parameter(enc, "x265:pools", "none"));
    if (preserve) {
        int enabled = -1;
        OK(heif_encoder_get_parameter_boolean(enc, flag, &enabled));
        assert(enabled == 0);
        OK(heif_encoder_set_parameter_boolean(enc, flag, 1));
        char value[16];
        OK(heif_encoder_get_parameter(enc, flag, value, sizeof value));
        assert(!strcmp(value, "1"));
        OK(heif_encoder_set_parameter(enc, flag, "false"));
        assert(heif_encoder_set_parameter(enc, flag, "invalid").code);
        assert(heif_encoder_set_parameter_integer(enc, flag, 1).code);
        assert(heif_encoder_set_parameter_string(enc, flag, "true").code);
        assert(heif_encoder_get_parameter_integer(enc, flag, &enabled).code);
        assert(heif_encoder_get_parameter_string(enc, flag, value, sizeof value).code);
        OK(heif_encoder_get_parameter_boolean(enc, flag, &enabled));
        assert(enabled == 0);
        OK(heif_encoder_set_parameter(enc, flag, "true"));
    }
    heif_image_handle *out = NULL;
    heif_error rc = heif_context_encode_image(ctx, im, enc, NULL, &out);
    if (reject) {
        assert(rc.code && !out && heif_context_get_number_of_top_level_images(ctx) == 0);
        printf("reject-%s,%d/%d\n", fmt, rc.code, rc.subcode);
    } else {
        OK(rc);
        assert(out != NULL);
        heif_image_handle_release(out);
        OK(heif_context_write_to_file(ctx, file));
    }
    heif_encoder_release(enc);
    heif_context_free(ctx);
}

int main(int argc, char **argv) {
    assert(argc == 5 || argc == 6);
    init(argv[1]);
    const char *op = argv[2], *fmt = argv[3], *file = argv[4];
    assert(!strcmp(fmt, "unci") || !strcmp(fmt, "heic") || !strcmp(fmt, "avif"));
    heif_image *im;
    if (!strcmp(op, "write") || !strcmp(op, "baseline")) {
        im = sensor_image();
        save(im, fmt, file, !strcmp(op, "write"), 0);
    } else if (!strcmp(op, "mismatch") || !strcmp(op, "malformed")) {
        im = load(file, !strcmp(op, "mismatch"), 0);
        assert(!heif_image_get_number_of_polarization_patterns(im));
        assert(!heif_image_get_number_of_sensor_bad_pixels_maps(im));
        assert(!heif_image_get_number_of_sensor_nucs(im));
        save(im, fmt, NULL, 1, 1);
    } else if (!strcmp(op, "packed")) {
        assert(argc == 6);
        im = load(file, 0, 1);
        assert(heif_image_get_number_of_polarization_patterns(im) == 2);
        save(im, fmt, argv[5], 1, 0);
    } else {
        im = load(file, 0, 0);
        int expected = strcmp(op, "opaque") != 0;
        verify_tables(im, fmt, expected);
        if (!strcmp(op, "copy")) {
            assert(argc == 6);
            save(im, fmt, argv[5], 1, 0);
        } else if (!strcmp(op, "crop")) {
            OK(heif_image_crop(im, 1, 0, 0, 0));
            save(im, fmt, NULL, 1, 1);
        } else if (!strcmp(op, "resize")) {
            heif_image *tmp = NULL;
            OK(heif_image_scale_image(im, &tmp, 32, 32, NULL));
            save(tmp, fmt, NULL, 1, 1);
            heif_image_release(tmp);
        } else {
            assert(!strcmp(op, "read") || !strcmp(op, "opaque"));
        }
    }
    heif_image_release(im);
    heif_deinit();
}
