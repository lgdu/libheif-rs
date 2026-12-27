// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile once against the installed upstream headers. Compare observable values,
// never padding, object addresses or diagnostic wording.
#include <cassert>
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <sys/stat.h>
#include <libheif/heif_cxx.h>
#include <libheif/heif_properties.h>
#include <libheif/heif_regions.h>
#include <libheif/heif_sequences.h>
#include <libheif/heif_uncompressed.h>

static void check(const char* name, heif::Error e, bool success = false) {
    assert(success == !e);
    printf("error,%s,%d/%d\n", name, e.get_code(), e.get_subcode());
}

static void regions(const char* file) {
    heif::Context ctx;
    ctx.read_from_file(file);
    try {
        ctx.get_image_handle(UINT32_MAX);
        assert(false);
    } catch (const heif::Error& e) {
        check("missing-image", e);
    }
    auto h = ctx.get_primary_image_handle();
    heif_region_item* r = nullptr;
    check("create-region", heif_image_handle_add_region_item(h.get_raw_image_handle(), 37, 29, &r), true);
    uint32_t w = 0, height = 0;
    heif_region_item_get_reference_size(r, &w, nullptr);
    heif_region_item_get_reference_size(r, nullptr, &height);
    assert(w == 37 && height == 29 && heif_region_item_get_id(r) != 0);
    heif_region* p = nullptr;
    int32_t x = 7, y = -2;
    check("add-point", heif_region_item_add_region_point(r, x, y, &p), true);
    check("point-null", heif_region_get_point(p, nullptr, &y));
    double a = 1;
    check("point-transformed-null", heif_region_get_point_transformed(p, 0, &a, nullptr));
    assert(a == 1 && y == -2);
    const int32_t pts[] = {1, -2, 7, 19, -8, 5};
    heif_region* q = p;
    check("polygon-negative", heif_region_item_add_region_polygon(r, pts, -1, &q));
    assert(!q);
    q = p;
    check("polyline-null", heif_region_item_add_region_polyline(r, nullptr, 3, &q));
    assert(!q);
    check("polygon", heif_region_item_add_region_polygon(r, pts, 3, &q), true);
    assert(heif_region_get_polyline_num_points(q) == 3);
    int32_t coords[6] = {};
    check("polygon-as-line", heif_region_get_polyline_points(q, coords), true);
    assert(!memcmp(pts, coords, sizeof(pts)));
    check("polygon-null", heif_region_get_polygon_points(q, nullptr));
    check("line-transformed-null", heif_region_get_polyline_points_transformed(q, 0, nullptr));
    check("wrong-type", heif_region_get_point(q, &x, &y));
    heif_region_release(q);
    check("line", heif_region_item_add_region_polyline(r, pts, 2, &q), true);
    assert(heif_region_get_polygon_num_points(q) == 2);
    check("line-as-polygon", heif_region_get_polygon_points(q, coords), true);
    assert(!memcmp(pts, coords, 4 * sizeof(*pts)));
    heif_region_release(q);
    const uint8_t bits[] = {0xa5, 0x66, 0};
    auto invalid = [&](const char* name, unsigned width, const uint8_t* data, size_t n) {
        heif_region* out = p;
        check(name, heif_region_item_add_region_inline_mask_data(r, x, y, width, 3, data, n, &out));
        assert(!out && heif_region_item_get_number_of_regions(r) == 3);
    };
    invalid("mask-null", 5, nullptr, 2);
    invalid("mask-empty", 0, bits, 0);
    invalid("mask-short", 5, bits, 1);
    invalid("mask-long", 5, bits, 3);
    uint8_t dst[2] = {};
    assert(!heif_region_get_inline_mask_data_len(p));
    check("wrong-mask", heif_region_get_inline_mask_data(p, &x, &y, &w, &height, dst));
    heif_image* rgb = nullptr;
    check("rgb", heif_image_create(5, 3, heif_colorspace_RGB, heif_chroma_444, &rgb), true);
    check("no-luma", heif_region_item_add_region_inline_mask(r, 0, 0, 5, 3, rgb, nullptr));
    heif_image_release(rgb);
    check("mask", heif_region_item_add_region_inline_mask_data(r, -4, 12, 5, 3, bits, 2, &q), true);
    assert(heif_region_get_inline_mask_data_len(q) == sizeof(dst));
    check("mask-null-coordinate", heif_region_get_inline_mask_data(q, &x, nullptr, &w, &height, dst));
    heif_image* mask = nullptr;
    check("mask-image-null-coordinate", heif_region_get_mask_image(q, nullptr, &y, &w, &height, &mask));
    assert(!mask);
    check("mask-get", heif_region_get_inline_mask_data(q, &x, &y, &w, &height, dst), true);
    assert(x == -4 && y == 12 && w == 5 && height == 3 && !memcmp(bits, dst, sizeof(dst)));
    check("mask-expand", heif_region_get_mask_image(q, &x, &y, &w, &height, &mask), true);
    size_t stride = 0;
    auto row = heif_image_get_plane_readonly2(mask, heif_channel_Y, &stride);
    for (unsigned i = 0; i < 15; ++i)
        assert(row[(i / 5) * stride + i % 5] == ((bits[i / 8] & (128 >> (i % 8))) ? 255 : 0));
    heif_image_release(mask);
    heif_region_release(q);
    auto id = heif_image_handle_get_item_id(h.get_raw_image_handle());
    check("ref", heif_region_item_add_region_referenced_mask(r, 1, -2, 8, 6, id, &q), true);
    check("ref-null", heif_region_get_referenced_mask_ID(q, &x, &y, &w, &height, nullptr));
    uint32_t got = 0;
    check("ref-get", heif_region_get_referenced_mask_ID(q, &x, &y, &w, &height, &got), true);
    assert(got == id && x == 1 && y == -2 && w == 8 && height == 6);
    heif_region* all[5] = {};
    assert(heif_region_item_get_number_of_regions(r) == 5);
    assert(heif_region_item_get_list_of_regions(r, all, 5) == 5);
    heif_region_item_release(r);
    assert(heif_region_get_type(p) == heif_region_type_point);
    assert(heif_region_get_type(q) == heif_region_type_referenced_mask);
    heif_region_release_many(all, 5);
    heif_region_release(q);
    heif_region_release(p);
}

static void options() {
    for (int src = 0; src <= 4; ++src) for (int dst = 0; dst <= 4; ++dst) {
        auto s = heif_sequence_encoding_options_alloc(), d = heif_sequence_encoding_options_alloc();
        assert(s && d && s->version == 3 && !s->output_nclx_profile);
        auto& c = s->color_conversion_options;
        assert(c.version == 1 && c.preferred_chroma_downsampling_algorithm == heif_chroma_downsampling_average);
        assert(c.preferred_chroma_upsampling_algorithm == heif_chroma_upsampling_bilinear);
        assert(!c.only_use_preferred_chroma_algorithm && s->save_alpha_channel == 1);
        assert(s->gop_structure == heif_sequence_gop_structure_lowdelay && !s->keyframe_distance_min);
        assert(!s->keyframe_distance_max && s->content_kind == heif_sequence_content_kind_auto);
        s->version = src;
        d->version = dst;
        auto profile = heif_nclx_color_profile_alloc();
        s->output_nclx_profile = profile;
        c.only_use_preferred_chroma_algorithm = true;
        s->gop_structure = heif_sequence_gop_structure_unrestricted;
        s->keyframe_distance_min = 3;
        s->keyframe_distance_max = 9;
        s->save_alpha_channel = 0;
        s->content_kind = heif_sequence_content_kind_video;
        heif_sequence_encoding_options_copy(d, s);
        heif_sequence_encoding_options_copy(d, nullptr);
        heif_sequence_encoding_options_copy(d, d);
        assert(d->version == dst);
        printf("sequence-options,%d-%d,%d/%d/%d/%d/%d/%d/%d\n", src, dst,
               d->output_nclx_profile == profile, d->color_conversion_options.only_use_preferred_chroma_algorithm,
               d->gop_structure, d->keyframe_distance_min, d->keyframe_distance_max, d->save_alpha_channel, d->content_kind);
        heif_sequence_encoding_options_release(s);
        heif_sequence_encoding_options_release(d);
        heif_nclx_color_profile_free(profile);
    }
    for (int src = 0; src <= 2; ++src) for (int dst = 0; dst <= 2; ++dst) {
        auto s = heif_unci_image_parameters_alloc(), d = heif_unci_image_parameters_alloc();
        assert(s && d && s->version == 1 && s->compression == heif_unci_compression_off);
        assert(!s->image_width && !s->image_height && !s->tile_width && !s->tile_height);
        s->version = src;
        d->version = dst;
        s->image_width = 35;
        s->image_height = 33;
        s->tile_width = 8;
        s->tile_height = 9;
        s->compression = heif_unci_compression_zlib;
        heif_unci_image_parameters_copy(d, s);
        heif_unci_image_parameters_copy(d, nullptr);
        heif_unci_image_parameters_copy(nullptr, s);
        heif_unci_image_parameters_copy(d, d);
        assert(d->version == dst);
        printf("unci-options,%d-%d,%u/%u/%u/%u/%d\n", src, dst, d->image_width, d->image_height,
               d->tile_width, d->tile_height, d->compression);
        heif_unci_image_parameters_release(s);
        heif_unci_image_parameters_release(d);
    }
    heif_sequence_encoding_options_release(nullptr);
    heif_unci_image_parameters_release(nullptr);
}

static void values() {
    float sentinel = heif_polarization_angle_no_filter();
    uint32_t bits = 0;
    memcpy(&bits, &sentinel, sizeof(bits));
    assert(bits == UINT32_MAX);
    for (uint32_t v : {0u, 0x80000000u, 0x7f800000u, 0x7fc00000u, 0xfffffffeu, UINT32_MAX}) {
        float angle;
        memcpy(&angle, &v, sizeof(v));
        printf("polarization,%08x,%d\n", v, heif_polarization_angle_is_no_filter(angle));
    }
    auto sample = heif_raw_sequence_sample_alloc();
    assert(sample && !heif_raw_sequence_sample_get_data_size(sample));
    size_t n = 33;
    heif_raw_sequence_sample_get_data(sample, &n);
    assert(!n);
    uint8_t data[] = {1, 0, 255, 2, 4};
    check("set-data", heif_raw_sequence_sample_set_data(sample, data, sizeof(data)), true);
    data[0] = 19;
    auto p = heif_raw_sequence_sample_get_data(sample, &n);
    assert(n == sizeof(data) && n == heif_raw_sequence_sample_get_data_size(sample));
    assert(*p == 1 && heif_raw_sequence_sample_get_data(sample, nullptr) == p);
    check("replace-data", heif_raw_sequence_sample_set_data(sample, data, 1), true);
    assert(*heif_raw_sequence_sample_get_data(sample, &n) == 19 && n == 1);
    check("clear-data", heif_raw_sequence_sample_set_data(sample, data, 0), true);
    assert(!heif_raw_sequence_sample_get_data_size(sample));
    heif_image* img = nullptr;
    check("create-image", heif_image_create(17, 13, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, &img), true);
    for (uint32_t ticks : {0u, 1u, 0x80000000u, UINT32_MAX}) {
        heif_raw_sequence_sample_set_duration(sample, ticks);
        heif_image_set_duration(img, ticks);
        heif_image_set_premultiplied_alpha(img, ticks & 1);
        printf("fields,%u,%u/%u/%d/%d/%d/%d/%d\n", ticks, heif_raw_sequence_sample_get_duration(sample),
               heif_image_get_duration(img), heif_image_get_primary_width(img), heif_image_get_primary_height(img),
               heif_image_get_colorspace(img), heif_image_get_chroma_format(img), heif_image_is_premultiplied_alpha(img));
    }
    heif_raw_sequence_sample_release(sample);
    heif_raw_sequence_sample_release(nullptr);
    heif_image_release(img);
}

int main(int argc, char** argv) {
    assert(argc == 3);
    Dl_info info;
    struct stat a, b;
    assert(dladdr((void*)heif_region_get_point, &info));
    assert(!stat(info.dli_fname, &a) && !stat(argv[1], &b) && a.st_dev == b.st_dev && a.st_ino == b.st_ino);
    puts("group,case,value");
    check("init", heif_init(nullptr), true);
    options();
    values();
    regions(argv[2]);
    heif_deinit();
}
