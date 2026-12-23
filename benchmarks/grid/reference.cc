// SPDX-License-Identifier: LGPL-3.0-or-later
// Public API probe for both directions of Grid interoperability.
#include <libheif/heif.h>

#include <array>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>

static void require(bool ok, const char* what) {
    if (!ok) throw std::runtime_error(what);
}

static void check(heif_error e) {
    if (e.code != heif_error_Ok) throw std::runtime_error(e.message);
}

template<class T, class F> static auto own(T* p, F release) {
    require(p, "null libheif object");
    return std::unique_ptr<T, F>(p, release);
}

static void write_grid(heif_context* ctx, bool heic, int orientation, bool even) {
    constexpr uint32_t tw = 96, th = 64, cols = 3, rows = 2;
    heif_encoder* raw = nullptr;
    check(heif_context_get_encoder_for_format(ctx, heic ? heif_compression_HEVC : heif_compression_AV1, &raw));
    auto encoder = own(raw, heif_encoder_release);
    check(heif_encoder_set_lossy_quality(raw, 80));
    if (heic) {
        check(heif_encoder_set_parameter_string(raw, "x265:pools", "none"));
        check(heif_encoder_set_parameter_string(raw, "x265:frame-threads", "1"));
    } else {
        check(heif_encoder_set_parameter_integer(raw, "threads", 1));
        check(heif_encoder_set_parameter_integer(raw, "speed", 6));
    }

    std::array<heif_image*, cols * rows> tiles{};
    auto release = [](auto* images) {
        for (auto* image : *images) if (image) heif_image_release(image);
    };
    auto guard = own(&tiles, release);
    for (uint32_t k = 0; k < tiles.size(); ++k) {
        check(heif_image_create(tw, th, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &tiles[k]));
        check(heif_image_add_plane(tiles[k], heif_channel_interleaved, tw, th, 8));
        size_t stride = 0;
        auto* rgb = heif_image_get_plane2(tiles[k], heif_channel_interleaved, &stride);
        require(rgb && stride >= tw * 3, "RGB plane");
        for (uint32_t y = 0; y < th; ++y) {
            for (uint32_t x = 0; x < tw; ++x) {
                auto* pixel = rgb + stride * y + 3 * x;
                pixel[0] = uint8_t(13 * x + 41 * k);
                pixel[1] = uint8_t(7 * y + 19 * k);
                pixel[2] = uint8_t(3 * x + y + 17 * k);
            }
        }
    }
    auto options = own(heif_encoding_options_alloc(), heif_encoding_options_free);
    heif_image_handle* raw_grid = nullptr;
    if (orientation == 0) {
        // v1.23.7 takes columns first in the implementation despite the header names.
        check(heif_context_encode_grid(ctx, tiles.data(), cols, rows, raw, options.get(), &raw_grid));
    } else {
        options->image_orientation = static_cast<heif_orientation>(orientation);
        check(heif_context_add_grid_image(ctx, even ? 238 : 239, even ? 116 : 117, cols, rows, options.get(), &raw_grid));
    }
    auto grid = own(raw_grid, heif_image_handle_release);
    if (orientation != 0) {
        for (uint32_t k : {0, 5, 2, 4, 1, 3}) {
            check(heif_context_add_image_tile(ctx, raw_grid, k % cols, k / cols, tiles[k], raw));
        }
    }
    check(heif_context_write_to_file(ctx, "grid.heif"));
}

static void dump(heif_image* img, const std::string& name, int channels, uint32_t w, uint32_t h, int depth) {
    auto image = own(img, heif_image_release);
    require(heif_image_get_width(img, heif_channel_interleaved) == int(w) &&
            heif_image_get_height(img, heif_channel_interleaved) == int(h) &&
            heif_image_get_bits_per_pixel_range(img, heif_channel_interleaved) == depth, "plane layout");
    size_t stride = 0;
    auto* pixels = heif_image_get_plane_readonly2(img, heif_channel_interleaved, &stride);
    require(pixels && stride >= w * channels, "plane stride");
    std::ofstream out(name, std::ios::binary);
    out.exceptions(std::ios::failbit | std::ios::badbit);
    for (uint32_t y = 0; y < h; ++y)
        out.write(reinterpret_cast<const char*>(pixels + y * stride), w * channels);
}

static void read_grid(heif_context* ctx, bool heic, int transform, int depth) {
    check(heif_context_read_from_file(ctx, "grid.heif", nullptr));
    heif_image_handle* raw = nullptr;
    check(heif_context_get_primary_image_handle(ctx, &raw));
    auto grid = own(raw, heif_image_handle_release);
    const bool alpha = heif_image_handle_has_alpha_channel(raw);
    const bool prem = heif_image_handle_is_premultiplied_alpha(raw);
    const auto chroma = depth == 8
        ? (alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB)
        : (alpha ? heif_chroma_interleaved_RRGGBBAA_LE : heif_chroma_interleaved_RRGGBB_LE);
    const int channels = (alpha ? 4 : 3) * (depth == 8 ? 1 : 2);
    heif_image_tiling t{};
    check(heif_image_handle_get_image_tiling(raw, transform, &t));
    std::cout << t.num_columns << ' ' << t.num_rows << ' ' << t.tile_width << ' ' << t.tile_height
              << ' ' << t.image_width << ' ' << t.image_height << ' ' << t.left_offset << ' '
              << t.top_offset << ' ' << alpha << ' ' << prem << '\n';
    auto options = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    options->num_codec_threads = 1;
    options->strict_decoding = 1;
    options->ignore_transformations = !transform;
    options->decoder_id = heic ? "libde265" : "dav1d";
    heif_image* img = nullptr;
    check(heif_decode_image(raw, &img, heif_colorspace_RGB, chroma, options.get()));
    dump(img, "full.ref", channels, t.image_width, t.image_height, depth);
    for (uint32_t y = 0; y < t.num_rows; ++y) {
        for (uint32_t x = 0; x < t.num_columns; ++x) {
            heif_item_id id;
            check(heif_image_handle_get_grid_image_tile_id(raw, transform, x, y, &id));
            std::cout << id << '\n';
            check(heif_image_handle_decode_image_tile(raw, &img, heif_colorspace_RGB, chroma, options.get(), x, y));
            dump(img, std::to_string(x) + "-" + std::to_string(y) + ".ref", channels, t.tile_width, t.tile_height, depth);
        }
    }
    heif_item_id outside;
    require(heif_image_handle_get_grid_image_tile_id(raw, transform, t.num_columns, 0, &outside).code != heif_error_Ok &&
            heif_image_handle_get_grid_image_tile_id(raw, transform, 0, t.num_rows, &outside).code != heif_error_Ok,
            "tile coordinates outside grid");
}

int main(int argc, char** argv) try {
    require(argc == 5, "expected read/write, codec and transform");
    require(!std::strcmp(heif_get_version(), "1.23.7") && heif_get_version_number() == LIBHEIF_NUMERIC_VERSION,
            "expected libheif 1.23.7");
    check(heif_init(nullptr));
    {
        auto ctx = own(heif_context_alloc(), heif_context_free);
        heif_context_set_max_decoding_threads(ctx.get(), 0);
        const bool heic = std::string(argv[2]) == "heic";
        if (std::string(argv[1]) == "write") write_grid(ctx.get(), heic, std::stoi(argv[3]), std::string(argv[4]) == "even");
        else read_grid(ctx.get(), heic, std::stoi(argv[3]), std::stoi(argv[4]));
    }
    heif_deinit();
    return 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
