// SPDX-License-Identifier: LGPL-3.0-or-later
#include "pictures.h"
static const char sample_xmp[] =
    "<x:xmpmeta xmlns:x='adobe:ns:meta/'><图像>长江</图像><label/></x:xmpmeta>";

static void make_mini(heif_context *c, const char *codec, int flags, int orientation, const char *path) {
    heif_encoder *e = encoder(c, codec);
    heif_image *img = raster(64, 64, heif_chroma_420, 8, (flags & 1) ? 8 : 0, 1);
    heif_encoding_options *o = heif_encoding_options_alloc();
    assert(o);
    o->save_alpha_channel = 1;
    o->image_orientation = (heif_orientation)orientation;
    heif_color_profile_nclx *color = heif_nclx_color_profile_alloc();
    assert(color);
    color->color_primaries = (heif_color_primaries)1;
    color->transfer_characteristics = (heif_transfer_characteristics)13;
    color->matrix_coefficients = (heif_matrix_coefficients)6;
    color->full_range_flag = !(flags & 512);
    if (!(flags & 256)) {
        OK(heif_image_set_nclx_color_profile(img, color));
        o->output_nclx_profile = color;
    }
    if (flags & 2) {
        uint8_t icc[16384];
        FILE *f = fopen("/usr/share/color/icc/sRGB.icc", "rb");
        assert(f);
        size_t n = fread(icc, 1, sizeof icc, f);
        assert(feof(f) && !fclose(f) && n);
        OK(heif_image_set_raw_color_profile(img, "prof", icc, n));
        o->save_two_colr_boxes_when_ICC_and_nclx_available = 1;
    }
    if (flags & 32)
        heif_image_set_premultiplied_alpha(img, 1);
    heif_image_handle *h = NULL;
    OK(heif_context_encode_image(c, img, e, o, &h));
    heif_encoding_options_free(o);
    heif_nclx_color_profile_free(color);
    if (flags & 4)
        OK(heif_context_add_exif_metadata(c, h, exif, sizeof exif));
    if (flags & 8)
        OK(heif_context_add_XMP_metadata2(c, h, sample_xmp, sizeof sample_xmp - 1,
                                          (flags & 16) ? heif_metadata_compression_deflate
                                                       : heif_metadata_compression_off));
    if (flags & 64)
        OK(heif_context_add_exif_metadata(c, h, exif, sizeof exif));
    heif_context_set_write_mini_format(c, (flags & 128) == 0);
    heif_error err = heif_context_write_to_file(c, path);
    printf("%d/%d\n", err.code, err.subcode);
    heif_image_handle_release(h);
    heif_image_release(img);
    heif_encoder_release(e);
}

int main(int argc, char **argv) {
    assert(argc == 6);
    init(argv[1]);
    heif_context *c = heif_context_alloc();
    make_mini(c, argv[2], atoi(argv[3]), atoi(argv[4]), argv[5]);
    heif_context_free(c);
    heif_deinit();
}
