// SPDX-License-Identifier: LGPL-3.0-or-later
// Link once to the upstream experimental build, then change only libheif.so.1.
#include <libheif/heif.h>
#include <libheif/heif_experimental.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <initializer_list>
#include <vector>

static void require(bool condition) {
    if (!condition) std::exit(3);
}

static void check(heif_error error) {
    if (error.code) {
        std::fprintf(stderr, "%d/%d %s\n", error.code, error.subcode, error.message);
        std::exit(2);
    }
}

static heif_image* image(int side, int slot) {
    heif_image* tile = nullptr;
    check(heif_image_create(side, side, heif_colorspace_YCbCr, heif_chroma_420, &tile));
    for (auto ch : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
        int n = ch == heif_channel_Y ? side : side / 2;
        check(heif_image_add_plane(tile, ch, n, n, 8));
        size_t stride = 0;
        auto p = heif_image_get_plane2(tile, ch, &stride);
        require(p && stride >= size_t(n));
        for (int y = 0; y < n; ++y) {
            for (int x = 0; x < n; ++x) {
                p[y * stride + x] = ch == heif_channel_Y ? 25 + 45 * slot + ((x + y) & 15)
                    : ch == heif_channel_Cb ? 105 + slot * 5 : 147 - slot * 5;
            }
        }
    }
    return tile;
}

static void pixels(heif_image* frame, int side) {
    for (auto ch : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
        int n = ch == heif_channel_Y ? side : side / 2;
        require(heif_image_get_width(frame, ch) == n && heif_image_get_height(frame, ch) == n);
        size_t stride = 0;
        auto p = heif_image_get_plane_readonly2(frame, ch, &stride);
        require(p && stride >= size_t(n));
        for (int y = 0; y < n; ++y)
            require(std::fwrite(p + y * stride, 1, n, stdout) == size_t(n));
    }
    heif_image_release(frame);
}

static void info(heif_context* ctx, heif_entity_group_id id,
                 const heif_item_id* ids, bool grid, bool emit, int unit = 64) {
    int n = 0;
    auto layers = heif_context_get_pyramid_entity_group_info(ctx, id, &n);
    require(layers && n == (grid ? 2 : 3));
    for (int i = 0; i < n; ++i) {
        int factor = 1 << i;
        const auto& layer = layers[i];
        require(layer.layer_image_id == ids[i] && layer.layer_binning == (1 << (n-1-i)));
        require(layer.tile_rows_in_layer == unsigned(grid ? factor : 1));
        require(layer.tile_columns_in_layer == unsigned(grid ? factor : 1));
        if (emit) {
            heif_image_handle* h = nullptr;
            check(heif_context_get_image_handle(ctx, ids[i], &h));
            heif_image* frame = nullptr;
            check(heif_decode_image(h, &frame, heif_colorspace_YCbCr, heif_chroma_420, nullptr));
            pixels(frame, unit * factor);
            heif_image_handle_release(h);
        }
    }
    heif_pyramid_layer_info_release(layers);
}

static void write(heif_context* ctx, const char* path, const char* mode,
                  heif_compression_format codec, int offset, int size) {
    heif_encoder* encoder = nullptr;
    check(heif_context_get_encoder_for_format(ctx, codec, &encoder));
    if (!std::strcmp(mode, "tili")) {
        heif_tiled_image_parameters params{};
        params.version = 1;
        params.image_width = 123;
        params.image_height = 119;
        params.tile_width = params.tile_height = 64;
        params.offset_field_length = offset;
        params.size_field_length = size;
        params.tiles_are_sequential = offset == 40;
        heif_image_handle* handle = nullptr;
        auto options = heif_encoding_options_alloc();
        check(heif_context_add_tiled_image(ctx, &params, options, encoder, &handle));
        heif_encoding_options_free(options);
        check(heif_context_set_primary_image(ctx, handle));
        for (int i = 0; i < 4; ++i) {
            int pos = params.tiles_are_sequential ? i : (i + 2) % 4;
            auto frame = image(64, pos);
            check(heif_context_add_image_tile(ctx, handle, pos % 2, pos / 2, frame, encoder));
            heif_image_release(frame);
        }
        heif_image_handle_release(handle);
    } else {
        const bool grid = !std::strcmp(mode, "grid");
        const int n = grid ? 2 : 3;
        heif_item_id ids[3]{};
        for (int i = n - 1; i >= 0; --i) {
            heif_image_handle* handle = nullptr;
            if (grid) {
                const int count = 1 << i;
                std::vector<heif_image*> tiles;
                for (int j = 0; j < count * count; ++j) tiles.push_back(image(64, j));
                check(heif_context_encode_grid(ctx, tiles.data(), count, count, encoder, nullptr, &handle));
                for (auto frame : tiles) heif_image_release(frame);
            } else {
                auto frame = image(64 << i, i);
                check(heif_context_encode_image(ctx, frame, encoder, nullptr, &handle));
                heif_image_release(frame);
            }
            ids[i] = heif_image_handle_get_item_id(handle);
            if (i == n - 1) check(heif_context_set_primary_image(ctx, handle));
            heif_image_handle_release(handle);
        }
        heif_item_id reverse[3]{};
        for (int i = 0; i < n; ++i) reverse[i] = ids[n-i-1];
        heif_entity_group_id id = 0;
        check(heif_context_add_pyramid_entity_group(ctx, reverse, n, &id));
        info(ctx, id, ids, grid, false);
    }
    check(heif_context_write_to_file(ctx, path));
    heif_encoder_release(encoder);
}

static void read(heif_context* ctx, const char* path, const char* mode) {
    check(heif_context_read_from_file(ctx, path, nullptr));
    if (!std::strcmp(mode, "tili")) {
        heif_image_handle* h = nullptr;
        check(heif_context_get_primary_image_handle(ctx, &h));
        heif_image_tiling t{};
        check(heif_image_handle_get_image_tiling(h, 1, &t));
        require(t.num_columns == 2 && t.num_rows == 2 && t.tile_width == 64 && t.tile_height == 64);
        require(t.image_width == 123 && t.image_height == 119);
        heif_image* frame = nullptr;
        auto status = heif_decode_image(h, &frame, heif_colorspace_YCbCr, heif_chroma_420, nullptr);
        require(status.code == heif_error_Unsupported_feature && status.subcode == heif_suberror_Unspecified);
        for (int pos : {3, 0, 2, 1, 3}) {
            check(heif_image_handle_decode_image_tile(h, &frame, heif_colorspace_YCbCr,
                                                      heif_chroma_420, nullptr, pos % 2, pos / 2));
            pixels(frame, 64);
        }
        heif_image_handle_release(h);
    } else {
        int count = 0;
        auto groups = heif_context_get_entity_groups(ctx, heif_fourcc('p','y','m','d'), 0, &count);
        const bool grid = !std::strcmp(mode, "grid");
        require(count == 1 && groups && groups[0].num_entities == (grid ? 2u : 3u));
        info(ctx, groups[0].entity_group_id, groups[0].entities, grid, true,
             !std::strcmp(mode, "official") ? 128 : 64);
        heif_entity_groups_release(groups, count);
    }
}

int main(int argc, char** argv) {
    if (argc != 7) return 1;
    auto ctx = heif_context_alloc();
    if (!std::strcmp(argv[1], "write")) {
        auto codec = !std::strcmp(argv[4], "av1") ? heif_compression_AV1 : heif_compression_HEVC;
        write(ctx, argv[2], argv[3], codec, std::atoi(argv[5]), std::atoi(argv[6]));
    } else read(ctx, argv[2], argv[3]);
    heif_context_free(ctx);
}
