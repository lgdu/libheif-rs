// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile once with the original API. Resolve the optional axis-aware
// functions only on the experimental Rust provider.
#include "../p235/pictures.h"
#include "heif_rs_tiling.h"

static __typeof__(&heif_rs_context_add_image_tile_at) put;
static __typeof__(&heif_rs_image_handle_decode_image_tile_at) get;
static unsigned axes, alpha, planes;
static uint32_t shape[8] = {2,1,1,1,1,1,1,1};

static void position(unsigned z, uint32_t *coord) {
    for (unsigned k = 0; k < axes; ++k) {
        coord[k] = z % shape[k];
        z /= shape[k];
    }
    assert(!z);
}

static void layout(heif_image_handle *h) {
    heif_image_tiling t = { .version = 1 };
    OK(heif_image_handle_get_image_tiling(h, 0, &t));
    assert(t.num_columns == 2 && t.num_rows == 1 && t.image_width == 123 &&
           t.image_height == 63 && t.tile_width == 64 && t.tile_height == 64);
    assert(t.number_of_extra_dimensions == axes);
    assert(!memcmp(shape, t.extra_dimension_size, 4 * axes));
}

static void produce(heif_context *c, const char *codec) {
    heif_encoder *e = encoder(c, codec);
    heif_image_handle *h = NULL;
    heif_tiled_image_parameters p = {
        .version = 1, .image_width = 123, .image_height = 63,
        .tile_width = 64, .tile_height = 64,
        .offset_field_length = 32, .size_field_length = 32,
        .number_of_extra_dimensions = 1
    };
    for (int i = 0; i < 3; ++i) {
        p.number_of_extra_dimensions = i == 2 ? 9 : 1;
        p.extra_dimensions[0] = i ? UINT32_MAX : 0;
        assert(heif_context_add_tiled_image(c, &p, NULL, e, &h).code && !h);
    }
    p.number_of_extra_dimensions = axes;
    memcpy(p.extra_dimensions, shape, 4 * axes);
    OK(heif_context_add_tiled_image(c, &p, NULL, e, &h));
    layout(h);
    OK(heif_context_set_primary_image(c, h));
    for (unsigned i = planes * 2; i-- > 0;) {
        unsigned x = i % 2, z = i / 2;
        uint32_t pos[8] = {0}, bad[8] = {2};
        position(z, pos);
        heif_image *img = raster(x ? 59 : 64, 63, heif_chroma_420, 8, alpha * 8, i + 1);
        if (!i) {
            assert(heif_context_write_to_file(c, "incomplete.heif").code);
            heif_context *other = heif_context_alloc();
            assert(put(other, h, 0, 0, pos, axes, img, e).code);
            heif_context_free(other);
            assert(put(c, h, 2, 0, pos, axes, img, e).code);
            assert(put(c, h, 0, 1, pos, axes, img, e).code);
            assert(put(c, h, 0, 0, pos, axes ? axes - 1 : 1, img, e).code);
            assert(put(c, h, 0, 0, pos, 9, img, e).code);
            assert(put(c, h, 0, 0, NULL, 1, img, e).code);
            if (axes)
                assert(put(c, h, 0, 0, bad, axes, img, e).code);
            OK(heif_context_add_image_tile(c, h, x, 0, img, e));
        } else {
            OK(put(c, h, x, 0, axes ? pos : NULL, axes, img, e));
            assert(put(c, h, x, 0, pos, axes, img, e).code);
            if (z == 0)
                assert(heif_context_add_image_tile(c, h, x, 0, img, e).code);
        }
        heif_image_release(img);
    }
    OK(heif_context_write_to_file(c, "volume.heif"));
    heif_image_handle_release(h);
    heif_encoder_release(e);
}

static void verify(heif_image *img, unsigned x, unsigned seed) {
    const heif_channel chs[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha};
    assert(!!heif_image_has_channel(img, heif_channel_Alpha) == alpha);
    for (unsigned k = 0; k < 3 + alpha; ++k) {
        size_t stride;
        const uint8_t *p = heif_image_get_plane_readonly2(img, chs[k], &stride);
        unsigned sub = k == 1 || k == 2;
        unsigned w = ((x ? 59 : 64) + sub) >> sub;
        unsigned h = (63 + sub) >> sub;
        assert(p && stride >= w && heif_image_get_width(img, chs[k]) >= (int)w);
        assert(heif_image_get_height(img, chs[k]) >= (int)h);
        assert(heif_image_get_bits_per_pixel_range(img, chs[k]) == 8);
        for (unsigned y = 0; y < h; ++y)
            for (unsigned j = 0; j < w; ++j)
                assert(p[stride*y+j] == (uint8_t)(7*j + 11*y + 13*seed + k*73));
    }
    heif_image_release(img);
}

static void read_tiles(heif_context *c, int z) {
    heif_image_handle *h = NULL;
    OK(heif_context_read_from_file(c, "selected.heif", NULL));
    OK(heif_context_get_primary_image_handle(c, &h));
    layout(h);
    heif_image *img = NULL;
    for (unsigned x = 0; x < 2; ++x) {
        OK(heif_image_handle_decode_image_tile(h, &img, heif_colorspace_YCbCr,
                                               heif_chroma_420, NULL, x, 0));
        verify(img, x, 2 * (z < 0 ? 0 : z) + x + 1);
    }
    if (z < 0) {
        for (unsigned i = 0; i < planes * 2; ++i) {
            uint32_t pos[8] = {0};
            position(i / 2, pos);
            // Charge the complete volume on every selection, including the
            // final nonzero coordinate. A failed call cannot consume a tile.
            heif_security_limits *limits = heif_context_get_security_limits(c);
            limits->max_number_of_tiles = planes * 2 - 1;
            img = (void *)1;
            heif_error short_budget = get(h, &img, heif_colorspace_YCbCr, heif_chroma_420,
                                          NULL, i % 2, 0, axes ? pos : NULL, axes);
            assert(!img && short_budget.code == 6 && short_budget.subcode == 1000);
            limits->max_number_of_tiles = planes * 2;
            OK(get(h, &img, heif_colorspace_YCbCr, heif_chroma_420, NULL,
                   i % 2, 0, axes ? pos : NULL, axes));
            verify(img, i % 2, i + 1);
        }
        uint32_t bad[8] = {2};
        for (int t = 0; t < 5; ++t) {
            img = (void *)1;
            assert(get(h, &img, heif_colorspace_YCbCr, heif_chroma_420, NULL,
                       t == 0 ? 2 : 0, t == 1, t == 3 ? NULL : bad,
                       t == 4 ? 9 : (axes ? axes : 1)).code && !img);
        }
    }
    heif_image_handle_release(h);
}

int main(int argc, char **argv) {
    assert(argc == 6);
    init(argv[1]);
    axes = atoi(argv[3]);
    alpha = atoi(argv[4]);
    assert(axes <= 8 && alpha <= 1);
    if (axes > 1)
        shape[axes-1] = 3;
    planes = axes > 1 ? 6 : (axes ? 2 : 1);
    int z = atoi(argv[5]);
    put = dlsym(RTLD_DEFAULT, "heif_rs_context_add_image_tile_at");
    get = dlsym(RTLD_DEFAULT, "heif_rs_image_handle_decode_image_tile_at");
    assert(z >= 0 ? !get && !put : get && put);
    heif_context *c = heif_context_alloc();
    if (z == -2)
        produce(c, argv[2]);
    else
        read_tiles(c, z);
    heif_context_free(c);
    heif_deinit();
    puts("ok");
}
