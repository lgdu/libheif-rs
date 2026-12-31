// SPDX-License-Identifier: LGPL-3.0-or-later
#include "pictures.h"

static void describe(heif_context *c, heif_item_id id) {
    const char *lang[] = {"zh", "zh", ""};
    const char *desc[] = {"第一项", "第二项", ""};
    const char *tag[] = {"legacy", "second", ""};
    for (int k = 0; k < 3; ++k) {
        heif_property_user_description u = {1, lang[k], "camera", desc[k], tag[k]};
        heif_property_id prop = 0;
        OK(heif_item_add_property_user_description(c, id, &u, &prop));
        assert(prop);
    }
    heif_property_id elng = 0;
    OK(heif_item_set_property_extended_language(c, id, "en-GB", &elng));
    assert(elng);
}

int main(int argc, char **argv) {
    assert(argc == 7);
    init(argv[1]);
    const char *codec = argv[2], *op = argv[3], *src = argv[4], *dest = argv[5];
    int method = atoi(argv[6]);
    uint8_t input[16384];
    FILE *file = fopen(src, "rb");
    assert(file);
    int length = (int)fread(input, 1, sizeof input, file);
    assert(feof(file) && !fclose(file) && length > 0);
    heif_context *c = heif_context_alloc();
    heif_encoder *e = encoder(c, codec);
    heif_image *img = raster(64, 64, heif_chroma_420, 8, 0, 1);
    heif_image_handle *h = NULL;
    OK(heif_context_encode_image(c, img, e, NULL, &h));
    heif_item_id primary = heif_image_handle_get_item_id(h);
    heif_item_id id = 0;
    if (!strcmp(op, "exif")) {
        OK(heif_context_add_exif_metadata(c, h, input, length));
    } else if (!strcmp(op, "xmp")) {
        OK(heif_context_add_XMP_metadata2(c, h, input, length, (heif_metadata_compression)method));
    } else if (!strcmp(op, "descriptions")) {
        describe(c, primary);
    } else if (!strcmp(op, "uri")) {
        OK(heif_context_add_generic_uri_metadata(c, h, input, length, uri, &id));
        OK(heif_item_set_item_name(c, id, "same"));
        OK(heif_context_add_uri_item(c, uri, input, length, &id));
        OK(heif_context_add_item_reference(c, TAG("cdsc"), id, primary));
        OK(heif_item_set_item_name(c, id, "same"));
        OK(heif_context_add_mime_item(c, "application/octet-stream", heif_metadata_compression_off, input,
                                      length, &id));
        OK(heif_context_add_item_reference(c, TAG("cdsc"), id, primary));
        OK(heif_item_set_item_name(c, id, "same"));
    } else if (!strcmp(op, "mime")) {
        for (int k = 3; k <= 5; ++k) {
            assert(heif_metadata_compression_method_supported((heif_metadata_compression)k));
            OK(heif_context_add_mime_item(c, "application/octet-stream", (heif_metadata_compression)k,
                                          input, length, &id));
            OK(heif_context_add_item_reference(c, TAG("cdsc"), id, primary));
            OK(heif_item_set_item_name(c, id, "measurement"));
        }
    } else
        abort();
    OK(heif_context_write_to_file(c, dest));
    puts("0/0");
    heif_image_handle_release(h);
    heif_image_release(img);
    heif_encoder_release(e);
    heif_context_free(c);
    heif_deinit();
}
