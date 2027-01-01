// SPDX-License-Identifier: LGPL-3.0-or-later
#include "../author.h"
#include <libheif/heif_regions.h>

int main(int argc, char **argv) {
    assert(argc == 3);
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    heif_image_handle *h = NULL;
    OK(heif_context_read_from_file(ctx, argv[2], NULL));
    OK(heif_context_get_primary_image_handle(ctx, &h));
    assert(heif_image_handle_get_number_of_region_items(h) == 2);
    for (heif_item_id id = 2; id <= 3; ++id) {
        heif_region_item *r = NULL;
        OK(heif_context_get_region_item(ctx, id, &r));
        uint32_t w, hgt;
        heif_region_item_get_reference_size(r, &w, &hgt);
        heif_region *points[255];
        int n = heif_region_item_get_list_of_regions(r, points, 255);
        assert(n == (int)(w * hgt) + 2);
        for (int i = 0; i < n; ++i) {
            int32_t x, y;
            double u, v;
            OK(heif_region_get_point(points[i], &x, &y));
            OK(heif_region_get_point_transformed(points[i], 1, &u, &v));
            printf("%u %d %d %.17g %.17g\n", id, x, y, u, v);
            heif_region_release(points[i]);
        }
        heif_region_item_release(r);
    }
    heif_image_handle_release(h);
    heif_context_free(ctx);
    heif_deinit();
}
