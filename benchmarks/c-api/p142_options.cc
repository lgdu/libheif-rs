// SPDX-License-Identifier: LGPL-3.0-or-later
// Small public-header probe. Only the second binary needs experimental exports.
#include <libheif/heif.h>
#include <array>
#include <cstdio>
#include <cstdlib>
#include <cstring>

static void check(heif_error error) {
    if (error.code) {
        std::fprintf(stderr, "%d/%d %s\n", error.code, error.subcode, error.message);
        std::exit(2);
    }
}

#ifndef TILED
static std::array<uint64_t, 19> fields(const heif_security_limits* p) {
    if (!p) std::exit(3);
    return {p->version, p->max_image_size_pixels, p->max_number_of_tiles,
            p->max_bayer_pattern_pixels, p->max_items, p->max_color_profile_size,
            p->max_memory_block_size, p->max_components, p->max_iloc_extents_per_item,
            p->max_size_entity_group, p->max_children_per_box, p->max_total_memory,
            p->max_sample_description_box_entries, p->max_sample_group_description_box_entries,
            p->max_sequence_frames, p->max_number_of_file_brands, p->max_bad_pixels,
            p->max_iso23001_17_pixel_size_bytes, p->parent != nullptr};
}

static void limits() {
    const auto normal = fields(heif_get_global_security_limits());
    const auto off = fields(heif_get_disabled_security_limits());
    if (normal == off || normal[0] != 4 || off[0] != 4) std::exit(4);
    for (auto it = off.begin() + 1; it != off.end(); ++it) if (*it) std::exit(5);
    unsetenv("LIBHEIF_SECURITY_LIMITS");
    auto initial = heif_context_alloc();
    for (const char* value : {static_cast<const char*>(nullptr), "", "off", "OFF", "Off", "0", "off ", "on"}) {
        if (value) setenv("LIBHEIF_SECURITY_LIMITS", value, 1);
        auto ctx = heif_context_alloc();
        const auto actual = fields(heif_context_get_security_limits(ctx));
        if (actual != normal && actual != off) std::exit(6);
        if (fields(heif_context_get_security_limits(initial)) != normal) std::exit(7);
        check(heif_context_set_security_limits(ctx, heif_get_global_security_limits()));
        if (fields(heif_context_get_security_limits(ctx)) != normal) std::exit(8);
        std::putchar(actual == normal ? 'G' : 'D');
        heif_context_free(ctx);
    }
    std::putchar('\n');
    for (auto v : normal) std::printf("%llu ", static_cast<unsigned long long>(v));
    std::putchar('\n');
    heif_context_free(initial);
}

static void parameters() {
    auto ctx = heif_context_alloc();
    const heif_encoder_descriptor* d = nullptr;
    if (heif_get_encoder_descriptors(heif_compression_AV1, "svt", &d, 1)) {
        heif_encoder* encoder = nullptr;
        check(heif_context_get_encoder(ctx, d, &encoder));
        const auto list = heif_encoder_list_parameters(encoder);
        for (int i = 0; list && list[i]; ++i) std::puts(heif_encoder_parameter_get_name(list[i]));
        heif_encoder_release(encoder);
    }
    heif_context_free(ctx);
}
#else
#include <libheif/heif_experimental.h>
static void tiled(const char* path, int layout) {
    auto ctx = heif_context_alloc();
    heif_encoder* encoder = nullptr;
    check(heif_context_get_encoder_for_format(ctx, heif_compression_AV1, &encoder));
    heif_tiled_image_parameters p{};
    p.version = 1;
    p.image_width = layout ? 96 : 128;
    p.image_height = layout ? 192 : 64;
    p.tile_width = p.tile_height = layout ? 96 : 64;
    p.compression_format_fourcc = heif_fourcc('t','e','s','t');
    p.offset_field_length = layout ? 48 : 40;
    p.size_field_length = layout ? 32 : 24;
    p.tiles_are_sequential = !layout;
    if (layout) {
        p.number_of_extra_dimensions = 2;
        p.extra_dimensions[0] = 1;
        p.extra_dimensions[1] = layout == 2 ? 0 : 1;
    }
    heif_image_handle* h = nullptr;
    auto opt = heif_encoding_options_alloc();
    auto result = heif_context_add_tiled_image(ctx, &p, opt, encoder, &h);
    if (layout == 2) {
        std::printf("%d/%d\n", result.code, result.subcode);
        if (h || !result.code) std::exit(9);
    } else {
        check(result);
        check(heif_context_set_primary_image(ctx, h));
        heif_image_tiling info{};
        check(heif_image_handle_get_image_tiling(h, 1, &info));
        std::printf("%u %u %u %u %u %u %u %u %u\n", info.image_width, info.image_height,
                    info.tile_width, info.tile_height, info.num_columns, info.num_rows,
                    info.number_of_extra_dimensions, info.extra_dimension_size[0], info.extra_dimension_size[1]);
        for (unsigned i = 0; i < 2; ++i) {
            heif_image* tile = nullptr;
            const int n = p.tile_width;
            check(heif_image_create(n, n, heif_colorspace_YCbCr, heif_chroma_420, &tile));
            for (auto channel : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
                const int side = channel == heif_channel_Y ? n : n / 2;
                check(heif_image_add_plane(tile, channel, side, side, 8));
                size_t stride;
                auto plane = heif_image_get_plane2(tile, channel, &stride);
                for (int row = 0; row < side; ++row)
                    std::memset(plane + row * stride, channel == heif_channel_Y ? 32 + 64*i : 128, side);
            }
            check(heif_context_add_image_tile(ctx, h, layout ? 0 : i, layout ? i : 0, tile, encoder));
            heif_image_release(tile);
        }
        check(heif_context_write_to_file(ctx, path));
        heif_image_handle_release(h);
    }
    heif_encoding_options_free(opt);
    heif_encoder_release(encoder);
    heif_context_free(ctx);
}
#endif

int main(int argc, char** argv) {
    check(heif_init(nullptr));
#ifndef TILED
    if (argc == 1) limits();
    else if (!std::strcmp(argv[1], "svt")) parameters();
    else return 1;
#else
    if (argc != 3) return 1;
    tiled(argv[1], std::atoi(argv[2]));
#endif
    heif_deinit();
}
