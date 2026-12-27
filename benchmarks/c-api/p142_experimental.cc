// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile the producer only with the upstream experimental provider. Build
// the reader separately so its imports consist exclusively of stable symbols.
#include <libheif/heif.h>
#include <initializer_list>
#include <cstdio>
#include <cstdlib>
#include <cstring>

static void check(heif_error e) {
    if (e.code) {
        std::fprintf(stderr, "%d/%d %s\n", e.code, e.subcode, e.message);
        std::exit(2);
    }
}

#ifdef PRODUCER
#include <libheif/heif_experimental.h>
static heif_image* make_image(int side, int y) {
    heif_image* image = nullptr;
    check(heif_image_create(side, side, heif_colorspace_YCbCr, heif_chroma_420, &image));
    for (auto channel : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
        const int n = channel == heif_channel_Y ? side : side / 2;
        check(heif_image_add_plane(image, channel, n, n, 8));
        size_t stride;
        uint8_t* plane = heif_image_get_plane2(image, channel, &stride);
        for (int row = 0; row < n; ++row) {
            std::memset(plane + row * stride, channel == heif_channel_Y ? y : 128, n);
        }
    }
    return image;
}

static void produce(heif_context* ctx, bool pyramid, const char* file) {
    heif_encoder* enc = nullptr;
    check(heif_context_get_encoder_for_format(ctx, heif_compression_AV1, &enc));
    if (pyramid) {
        heif_item_id ids[2];
        for (int i = 0; i < 2; ++i) {
            auto image = make_image(128 >> i, 50 + 80 * i);
            heif_image_handle* handle = nullptr;
            check(heif_context_encode_image(ctx, image, enc, nullptr, &handle));
            ids[i] = heif_image_handle_get_item_id(handle);
            heif_image_handle_release(handle);
            heif_image_release(image);
        }
        heif_item_id group;
        check(heif_context_add_pyramid_entity_group(ctx, ids, 2, &group));
        int n = 0;
        auto layers = heif_context_get_pyramid_entity_group_info(ctx, group, &n);
        if (!layers || n != 2) std::exit(3);
        for (int i = 0; i < n; ++i) {
            const auto& l = layers[i];
            if (l.layer_image_id != ids[1-i] || l.layer_binning != 2 - i ||
                l.tile_rows_in_layer != 1 || l.tile_columns_in_layer != 1) std::exit(4);
        }
        heif_pyramid_layer_info_release(layers);
    } else {
        heif_tiled_image_parameters params{};
        params.version = 1;
        params.image_width = 128;
        params.image_height = params.tile_width = params.tile_height = 64;
        params.offset_field_length = 40;
        params.size_field_length = 24;
        params.tiles_are_sequential = 1;
        heif_image_handle* handle = nullptr;
        auto options = heif_encoding_options_alloc();
        check(heif_context_add_tiled_image(ctx, &params, options, enc, &handle));
        check(heif_context_set_primary_image(ctx, handle));
        for (int i = 0; i < 2; ++i) {
            auto tile = make_image(64, 50 + 80 * i);
            check(heif_context_add_image_tile(ctx, handle, i, 0, tile, enc));
            heif_image_release(tile);
        }
        heif_image_handle_release(handle);
        heif_encoding_options_free(options);
    }
    check(heif_context_write_to_file(ctx, file));
    heif_encoder_release(enc);
}
#else
static void inspect(heif_context* ctx, bool pyramid, const char* file) {
    check(heif_context_read_from_file(ctx, file, nullptr));
    int n = 0;
    auto groups = heif_context_get_entity_groups(ctx, heif_fourcc('p','y','m','d'), 0, &n);
    if (pyramid && (n != 1 || !groups || groups[0].num_entities != 2)) std::exit(5);
    for (int i = 0; i < 2; ++i) {
        heif_image_handle* handle = nullptr;
        heif_image* decoded = nullptr;
        if (pyramid) {
            auto id = groups[0].entities[i];
            check(heif_context_get_image_handle(ctx, id, &handle));
            check(heif_decode_image(handle, &decoded, heif_colorspace_YCbCr, heif_chroma_420, nullptr));
            std::printf("layer %d item %u ", i, id);
        } else {
            check(heif_context_get_primary_image_handle(ctx, &handle));
            heif_image_tiling tiling{};
            check(heif_image_handle_get_image_tiling(handle, 1, &tiling));
            if (tiling.num_columns != 2 || tiling.num_rows != 1) std::exit(6);
            check(heif_image_handle_decode_image_tile(handle, &decoded, heif_colorspace_YCbCr,
                                                      heif_chroma_420, nullptr, i, 0));
            std::printf("tile %d ", i);
        }
        int side = pyramid ? (64 << i) : 64;
        size_t stride;
        auto p = heif_image_get_plane_readonly2(decoded, heif_channel_Y, &stride);
        if (!p || heif_image_get_width(decoded, heif_channel_Y) != side ||
            heif_image_get_height(decoded, heif_channel_Y) != side) std::exit(7);
        unsigned sum = 0;
        for (int row = 0; row < side; ++row)
            for (int x = 0; x < side; ++x) sum += p[row * stride + x];
        std::printf("%dx%d Y=%u\n", side, side, sum);
        heif_image_release(decoded);
        heif_image_handle_release(handle);
    }
    if (groups) heif_entity_groups_release(groups, n);
}
#endif

int main(int argc, char** argv) {
    if (argc != 3) return 1;
    auto ctx = heif_context_alloc();
    const bool pyramid = !std::strcmp(argv[1], "pymd");
#ifdef PRODUCER
    produce(ctx, pyramid, argv[2]);
#else
    inspect(ctx, pyramid, argv[2]);
#endif
    heif_context_free(ctx);
}
