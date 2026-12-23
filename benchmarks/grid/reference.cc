// SPDX-License-Identifier: LGPL-3.0-or-later
// Public API probe for both directions of Grid interoperability.
#include <libheif/heif.h>
#include <libheif/heif_items.h>

#include <array>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <iostream>
#include <memory>
#include <sstream>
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

static void dump_channel(std::ofstream& out, heif_image* img, heif_channel ch, int bits) {
    size_t stride = 0;
    const uint8_t* pixels = heif_image_get_plane_readonly2(img, ch, &stride);
    int w = heif_image_get_width(img, ch);
    int h = heif_image_get_height(img, ch);
    require(pixels && w > 0 && h > 0 && heif_image_get_bits_per_pixel_range(img, ch) == bits, "native plane");
    size_t pitch = size_t(w) * (bits == 8 ? 1 : 2);
    require(stride >= pitch, "native stride");
    for (int y = 0; y < h; ++y)
        out.write(reinterpret_cast<const char*>(pixels + y * stride), pitch);
}

// Preserve source sampling and bit depth, including libheif's promotion
// to 4:4:4 where a transformation cannot preserve the chroma lattice.
static void dump_planes(heif_image* img, const std::string& name, int depth, int alpha,
                        heif_image* separate_mask = nullptr) {
    bool mono = heif_image_get_colorspace(img) == heif_colorspace_monochrome;
    require(mono || heif_image_get_colorspace(img) == heif_colorspace_YCbCr, "expected native YCbCr");
    std::cout << heif_image_get_width(img, heif_channel_Y) << ' '
              << heif_image_get_height(img, heif_channel_Y) << ' '
              << (mono ? 0 : int(heif_image_get_chroma_format(img))) << ' ' << depth << '\n';
    std::ofstream out(name, std::ios::binary);
    out.exceptions(std::ios::failbit | std::ios::badbit);
    for (auto ch : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha}) {
        if (mono && (ch == heif_channel_Cb || ch == heif_channel_Cr)) continue;
        int bits = ch == heif_channel_Alpha ? alpha : depth;
        if (!bits) continue;
        if (ch == heif_channel_Alpha && separate_mask) {
            dump_channel(out, separate_mask, heif_channel_Y, bits);
        } else {
            dump_channel(out, img, ch, bits);
        }
    }
}

static void read_planes(heif_image_handle* raw, bool heic, int depth, int alpha, bool canvas_only,
                        bool writer, bool is_grid, const std::string& prefix) {
    auto options = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    options->num_codec_threads = 1;
    options->strict_decoding = 1;
    options->decoder_id = heic ? "libde265" : "dav1d";
    options->output_image_nclx_profile_passthrough = true;
    require(bool(heif_image_handle_has_alpha_channel(raw)) == bool(alpha), "alpha channel");
    const bool prem = heif_image_handle_is_premultiplied_alpha(raw);
    if (alpha) std::cout << alpha << ' ' << prem << '\n';
    heif_image* img = nullptr;
    const auto cs = heif_colorspace_undefined;
    const auto chroma = heif_chroma_undefined;
    check(heif_decode_image(raw, &img, cs, chroma, options.get()));
    const int w = heif_image_get_width(img, heif_channel_Y);
    const int h = heif_image_get_height(img, heif_channel_Y);
    {
        auto canvas = own(img, heif_image_release);
        require(bool(heif_image_is_premultiplied_alpha(img)) == prem, "alpha association");
        dump_planes(img, prefix + "planes.ref", depth, alpha);
    }
    if (canvas_only) return;
    std::ifstream margins(prefix + "crops");
    std::ofstream changes;
    if (writer && alpha) {
        changes.exceptions(std::ios::failbit | std::ios::badbit);
        changes.open("alpha-depth-changes");
    }

    heif_image_tiling t{};
    check(heif_image_handle_get_image_tiling(raw, true, &t));
    std::cout << t.num_columns << ' ' << t.num_rows << ' ' << t.tile_width << ' ' << t.tile_height
              << ' ' << t.image_width << ' ' << t.image_height << ' ' << t.left_offset << ' '
              << t.top_offset << '\n';
    for (uint32_t y = 0; y < t.num_rows; ++y) {
        for (uint32_t x = 0; x < t.num_columns; ++x) {
            heif_item_id id;
            auto lookup = heif_image_handle_get_grid_image_tile_id(raw, true, x, y, &id);
            if (is_grid) check(lookup);
            else require(lookup.code == heif_error_Usage_error, "tile ID for non-grid");
            std::cout << (is_grid ? id : 0) << ' ';
            check(heif_image_handle_decode_image_tile(raw, &img, cs, chroma, options.get(), x, y));
            auto tile = own(img, heif_image_release);
            auto name = prefix + std::to_string(x) + "-" + std::to_string(y);
            dump_planes(img, name + ".ref", depth, alpha);
            // The public tile API omits the parent aperture. Reproduce
            // local clipping separately with the public cropping API.
            int l, r, top, b;
            require(bool(margins >> l >> r >> top >> b), "tile crop");
            check(heif_image_crop(img, l, r, top, b));
            int bits = alpha ? heif_image_get_bits_per_pixel_range(img, heif_channel_Alpha) : 0;
            if (writer && alpha && bits != alpha) {
                // In v1.23.7 a joint crop requiring chroma upsampling can also
                // change Alpha precision. Keep the actual result for writer.py
                // and obtain a native-depth comparison via the auxiliary handle.
                require(bits == depth, "joint crop Alpha depth");
                changes << x << ' ' << y << ' ' << bits << '\n';
                std::ofstream joint(name + ".joint", std::ios::binary);
                joint.exceptions(std::ios::failbit | std::ios::badbit);
                dump_channel(joint, img, heif_channel_Alpha, bits);
                heif_item_id id;
                require(heif_image_handle_get_list_of_auxiliary_image_IDs(raw, 0, &id, 1) == 1, "aux ID");
                heif_image_handle* aux = nullptr;
                check(heif_image_handle_get_auxiliary_image_handle(raw, id, &aux));
                auto handle = own(aux, heif_image_handle_release);
                heif_image* mask = nullptr;
                check(heif_image_handle_decode_image_tile(aux, &mask, cs, chroma, options.get(), x, y));
                auto channel = own(mask, heif_image_release);
                check(heif_image_crop(mask, l, r, top, b));
                dump_planes(img, name + "-visible.ref", depth, alpha, mask);
            } else {
                dump_planes(img, name + "-visible.ref", depth, alpha);
            }
        }
    }
    if (alpha || !prefix.empty()) return;
    options->output_image_nclx_profile_passthrough = false;
    const auto rgb = depth == 8 ? heif_chroma_interleaved_RGB : heif_chroma_interleaved_RRGGBB_LE;
    check(heif_decode_image(raw, &img, heif_colorspace_RGB, rgb, options.get()));
    dump(img, "rgb.ref", depth == 8 ? 3 : 6, w, h, depth);
    if (depth > 8) {
        check(heif_decode_image(raw, &img, heif_colorspace_RGB, heif_chroma_interleaved_RGB, options.get()));
        dump(img, "rgb8.ref", 3, w, h, 8);
    }
}

static void read_native(heif_context* ctx, bool heic, int depth, int alpha, bool canvas_only, bool writer) {
    check(heif_context_read_from_file(ctx, "grid.heif", nullptr));
    heif_image_handle* raw = nullptr;
    check(heif_context_get_primary_image_handle(ctx, &raw));
    auto grid = own(raw, heif_image_handle_release);
    read_planes(raw, heic, depth, alpha, canvas_only, writer, true, "");
}

// Validate the original graph specification, including repeated inputs, before
// comparing each item's own frame and random-access tiles by ID.
static void read_derived(heif_context* ctx, bool heic, int depth) {
    check(heif_context_read_from_file(ctx, "grid.heif", nullptr));
    heif_item_id primary;
    check(heif_context_get_primary_image_ID(ctx, &primary));
    require(primary == 1 && heif_context_get_number_of_top_level_images(ctx) == 1, "derived primary");
    const int count = heif_context_get_number_of_items(ctx);
    std::ifstream graph("graph");
    std::string line;
    for (int i = 1; i <= count; ++i) {
        require(bool(std::getline(graph, line)), "missing node");
        std::istringstream node(line);
        std::string type;
        require(bool(node >> type) && type.size() == 4, "node type");
        require(heif_item_get_item_type(ctx, i) == heif_fourcc(type[0], type[1], type[2], type[3]), "item type");
        require(bool(heif_item_is_item_hidden(ctx, i)) == (i != 1), "hidden flag");
        uint32_t kind = 0;
        heif_item_id* inputs = nullptr;
        const auto n = heif_context_get_item_references(ctx, i, 0, &kind, &inputs);
        require(!n || kind == heif_fourcc('d','i','m','g'), "dimg type");
        heif_item_id expected;
        for (size_t j = 0; j < n; ++j)
            require(bool(node >> expected) && expected == inputs[j], "dimg order");
        heif_release_item_references(ctx, &inputs);
        require(!(node >> expected) && !heif_context_get_item_references(ctx, i, 1, nullptr, nullptr), "dimg count");
        heif_image_handle* raw = nullptr;
        check(heif_context_get_image_handle(ctx, i, &raw));
        auto item = own(raw, heif_image_handle_release);
        read_planes(raw, heic, depth, 0, false, false, type == "grid", i == 1 ? "" : std::to_string(i) + "-");
    }
    require(!std::getline(graph, line), "missing item");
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
    if (std::string(argv[1]) == "concat") {
        for (int a = 0; a <= 9; ++a)
            for (int b = 0; b <= 9; ++b)
                std::cout << int(heif_orientation_concat(heif_orientation(a), heif_orientation(b))) << '\n';
        return 0;
    }
    check(heif_init(nullptr));
    {
        auto ctx = own(heif_context_alloc(), heif_context_free);
        heif_context_set_max_decoding_threads(ctx.get(), 0);
        const bool heic = std::string(argv[2]) == "heic";
        if (std::string(argv[1]) == "write") write_grid(ctx.get(), heic, std::stoi(argv[3]), std::string(argv[4]) == "even");
        else if (std::string(argv[1]) == "derived") read_derived(ctx.get(), heic, std::stoi(argv[4]));
        else if (std::string(argv[1]) == "native" || std::string(argv[1]) == "canvas" || std::string(argv[1]) == "writer")
            read_native(ctx.get(), heic, std::stoi(argv[4]), std::stoi(argv[3]),
                        std::string(argv[1]) == "canvas", std::string(argv[1]) == "writer");
        else read_grid(ctx.get(), heic, std::stoi(argv[3]), std::stoi(argv[4]));
    }
    heif_deinit();
    return 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
