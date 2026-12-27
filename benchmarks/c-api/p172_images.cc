// SPDX-License-Identifier: LGPL-3.0-or-later
// One client for both libheif 1.23.7 and the experimental Rust build.
#include <libheif/heif.h>
#ifndef P172_STABLE
#include <libheif/heif_experimental.h>
#endif
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <string>

static void require(bool ok, int line) {
    if (!ok) {
        std::fprintf(stderr, "failed check on line %d\n", line);
        std::exit(3);
    }
}
#define VERIFY(expr) require((expr), __LINE__)
#define check(expr) check_impl(expr, __LINE__)

static void check_impl(heif_error e, int line) {
    if (e.code) {
        std::fprintf(stderr, "line %d, %d/%d %s\n", line, e.code, e.subcode, e.message);
        std::exit(2);
    }
}

static bool subsampled(heif_channel c) {
    return c == heif_channel_Cb || c == heif_channel_Cr;
}

static heif_image* image(int width, int height, int slot, int alpha, bool pad) {
    heif_image* img = nullptr;
    int w = pad ? 64 : width, h = pad ? 64 : height;
    check(heif_image_create(w, h, heif_colorspace_YCbCr, heif_chroma_420, &img));
    for (auto c : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha}) {
        if (!alpha && c == heif_channel_Alpha) continue;
        int s = subsampled(c) ? 2 : 1;
        int cols = (w+s-1)/s, rows = (h+s-1)/s;
        check(heif_image_add_plane(img, c, cols, rows, 8));
        size_t stride = 0;
        auto plane = heif_image_get_plane2(img, c, &stride);
        VERIFY(plane && stride >= size_t(cols));
        for (int y = 0; y < rows; ++y) {
            for (int x = 0; x < cols; ++x) {
                // Independent edge extension in the client for padded controls.
                int u = std::min(x, (width-1)/s), v = std::min(y, (height-1)/s);
                int k = (u * 5 + v * 7) & 15;
                plane[y * stride + x] = c == heif_channel_Alpha ? 120 + slot * 30 + k :
                    c == heif_channel_Y ? 32 + slot * 22 + k :
                    c == heif_channel_Cb ? 108 + k : 140 - k;
            }
        }
    }
    if (alpha == 2) heif_image_set_premultiplied_alpha(img, 1);
    return img;
}

static void write(heif_context* ctx, const char* path, std::string mode,
                  heif_compression_format codec, int width, int height, int alpha, bool pad) {
    heif_encoder* enc = nullptr;
    check(heif_context_get_encoder_for_format(ctx, codec, &enc));
    heif_image_handle* handle = nullptr;
    if (mode == "pymd" || mode == "leaf") {
        // Interleave IDs from two groups. Neither the item order nor the
        // argument order is the expected resolution order.
        [[maybe_unused]] heif_item_id ids[2][3]{};
        for (int i = mode == "leaf" ? 0 : 5; i >= 0; --i) {
            int n = mode == "leaf" ? 96 : 64 << (i/2);
            auto img = image(n, n, i, 0, false);
            check(heif_context_encode_image(ctx, img, enc, nullptr, &handle));
            ids[i%2][i/2] = heif_image_handle_get_item_id(handle);
            if (i == 0) check(heif_context_set_primary_image(ctx, handle));
            heif_image_handle_release(handle);
            heif_image_release(img);
        }
#ifndef P172_STABLE
        if (mode == "pymd") {
            for (auto &group : ids) {
                heif_item_id order[] = {group[1], group[2], group[0]};
                heif_entity_group_id id = 0;
                check(heif_context_add_pyramid_entity_group(ctx, order, 3, &id));
            }
        }
#endif
    } else {
        auto options = heif_encoding_options_alloc();
        options->save_alpha_channel = alpha != 0;
        if (mode == "grid") {
            check(heif_context_add_grid_image(ctx, width, height, 2, 2, options, &handle));
        } else {
#ifdef P172_STABLE
            std::exit(4);
#else
            heif_tiled_image_parameters p{};
            p.version = 1;
            p.image_width = width;
            p.image_height = height;
            p.tile_width = p.tile_height = 64;
            p.offset_field_length = 48;
            p.size_field_length = 24;
            check(heif_context_add_tiled_image(ctx, &p, options, enc, &handle));
#endif
        }
        heif_encoding_options_free(options);
        if (mode == "tili") check(heif_context_set_primary_image(ctx, handle));
        for (int i : {3, 0, 2, 1}) {
            int w = i%2 ? width - 64 : 64, h = i/2 ? height - 64 : 64;
            if (!pad && i == 0) {
                // A rejected interior tile must not consume this slot.
                auto bad = image(w-1, h, i, alpha, false);
                VERIFY(heif_context_add_image_tile(ctx, handle, 0, 0, bad, enc).code);
                heif_image_release(bad);
                if (alpha) {
                    bad = image(w, h, i, 0, false);
                    VERIFY(heif_context_add_image_tile(ctx, handle, 0, 0, bad, enc).code);
                    heif_image_release(bad);
                }
            }
            auto img = image(w, h, i, alpha, pad);
            check(heif_context_add_image_tile(ctx, handle, i%2, i/2, img, enc));
            VERIFY(heif_image_get_width(img, heif_channel_Y) == (pad ? 64 : w));
            heif_image_release(img);
        }
        heif_image_handle_release(handle);
    }
    check(heif_context_write_to_file(ctx, path));
    heif_encoder_release(enc);
}

static void pixels(heif_image* frame, int width, int height, int alpha) {
    for (auto c : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha}) {
        if (!alpha && c == heif_channel_Alpha) continue;
        int s = subsampled(c) ? 2 : 1;
        int cols = (width+s-1)/s, rows = (height+s-1)/s;
        VERIFY(heif_image_get_width(frame, c) == cols && heif_image_get_height(frame, c) == rows);
        size_t stride = 0;
        auto plane = heif_image_get_plane_readonly2(frame, c, &stride);
        VERIFY(plane && stride >= size_t(cols));
        for (int y = 0; y < rows; ++y)
            VERIFY(std::fwrite(plane + y * stride, 1, cols, stdout) == size_t(cols));
    }
    heif_image_release(frame);
}

static void read(heif_context* ctx, const char* path, std::string mode,
                 int width, int height, int alpha) {
    check(heif_context_read_from_file(ctx, path, nullptr));
    heif_image_handle* handle = nullptr;
    heif_image* frame = nullptr;
#ifndef P172_STABLE
    if (mode == "pymd") {
        int count = 0;
        auto groups = heif_context_get_entity_groups(ctx, heif_fourcc('p','y','m','d'), 0, &count);
        VERIFY(groups && count == 2 && groups[0].entity_group_id != groups[1].entity_group_id);
        for (int g = 0; g < count; ++g) {
            int n = 0;
            auto layers = heif_context_get_pyramid_entity_group_info(ctx, groups[g].entity_group_id, &n);
            VERIFY(layers && n == 3 && groups[g].num_entities == 3);
            for (int i = 0; i < n; ++i) {
                auto l = layers[i];
                VERIFY(l.layer_image_id == groups[g].entities[i] && l.layer_binning == (4 >> i));
                VERIFY(l.tile_rows_in_layer == 1 && l.tile_columns_in_layer == 1);
                check(heif_context_get_image_handle(ctx, l.layer_image_id, &handle));
                check(heif_decode_image(handle, &frame, heif_colorspace_YCbCr, heif_chroma_420, nullptr));
                pixels(frame, 64 << i, 64 << i, 0);
                heif_image_handle_release(handle);
            }
            heif_pyramid_layer_info_release(layers);
        }
        heif_entity_groups_release(groups, count);
        return;
    }
#endif
    check(heif_context_get_primary_image_handle(ctx, &handle));
    VERIFY(heif_image_handle_get_width(handle) == width);
    VERIFY(heif_image_handle_get_height(handle) == height);
    VERIFY(!!heif_image_handle_has_alpha_channel(handle) == (alpha != 0));
    // Grid stores prem on each colour tile. Only a direct auxiliary
    // relationship reports premultiplied alpha on the canvas handle.
    VERIFY(!!heif_image_handle_is_premultiplied_alpha(handle) == (alpha == 2 && mode == "tili"));
    if (mode == "tili") {
        for (int pos : {3, 0, 1, 2, 3}) {
            check(heif_image_handle_decode_image_tile(handle, &frame, heif_colorspace_YCbCr,
                                                      heif_chroma_420, nullptr, pos%2, pos/2));
            pixels(frame, 64, 64, alpha);
        }
    } else {
        check(heif_decode_image(handle, &frame, heif_colorspace_YCbCr, heif_chroma_420, nullptr));
        pixels(frame, width, height, alpha);
    }
    heif_image_handle_release(handle);
}

int main(int argc, char** argv) {
    if (argc != 9) return 1;
    auto ctx = heif_context_alloc();
    int w = std::atoi(argv[5]), h = std::atoi(argv[6]), alpha = std::atoi(argv[7]);
    if (std::string(argv[1]) == "write") {
        auto codec = std::string(argv[4]) == "av1" ? heif_compression_AV1 : heif_compression_HEVC;
        write(ctx, argv[2], argv[3], codec, w, h, alpha, std::atoi(argv[8]));
    } else read(ctx, argv[2], argv[3], w, h, alpha);
    heif_context_free(ctx);
}
