// SPDX-License-Identifier: LGPL-3.0-or-later
#include "pictures.h"
#include <libheif/heif_experimental.h>

static void write_layers(heif_context *c, const char *codec, int grid, int order, int unified,
                         const char *path) {
    heif_context_set_unif(c, unified);
    heif_encoder *e = encoder(c, codec);
    heif_track *t = order == 0 ? visual(c) : NULL;
    unsigned low = still(c, e, 64, 0, 1, 0), high = still(c, e, 128, grid, 2, 1);
    if (order == 1)
        t = visual(c);
    unsigned g = 0, ids[] = {high, low};
    heif_error group = heif_context_add_pyramid_entity_group(c, ids, 2, &g);
    if (order == 2)
        t = visual(c);
    unsigned movie = t ? heif_track_get_id(t) : 0;
    if (t) {
        frames(e, t);
        heif_track_release(t);
    }
    heif_error written = group;
    if (!group.code)
        written = heif_context_write_to_file(c, path);
    printf("%u,%u,%u,%u,%d/%d,%d/%d\n", low, high, movie, g, group.code, group.subcode, written.code,
           written.subcode);
    heif_encoder_release(e);
}
static void read_layers(heif_context *c, unsigned group, const char *path) {
    OK(heif_context_read_from_file(c, path, NULL));
    int count = 0;
    heif_pyramid_layer_info *layers = heif_context_get_pyramid_entity_group_info(c, group, &count);
    assert(count == 2 && layers);
    unsigned id;
    OK(heif_context_get_primary_image_ID(c, &id));
    printf("%u", id);
    for (int i = 0; i < count; ++i) {
        const heif_pyramid_layer_info *layer = &layers[i];
        printf(",%u.%u.%u.%u", layer->layer_image_id, layer->layer_binning, layer->tile_rows_in_layer,
               layer->tile_columns_in_layer);
    }
    putchar('\n');
    heif_pyramid_layer_info_release(layers);
}
int main(int argc, char **argv) {
    assert(argc >= 5);
    init(argv[1]);
    heif_context *c = heif_context_alloc();
    if (!strcmp(argv[2], "read"))
        read_layers(c, atoi(argv[3]), argv[4]);
    else {
        assert(argc == 8);
        write_layers(c, argv[3], atoi(argv[4]), atoi(argv[5]), atoi(argv[6]), argv[7]);
    }
    heif_context_free(c);
    heif_deinit();
}
