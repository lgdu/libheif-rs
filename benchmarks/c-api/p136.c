// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise the same calls in C11 and C++17 with each provider.
#include "author.h"
#include <libheif/heif_regions.h>
#include <libheif/heif_plugin.h>
#ifdef __cplusplus
#include <libheif/heif_cxx.h>
#endif

static const uint8_t icc[] = {'p', '1', '3', '6', 0, 255, 8, 9, 0};
static const heif_content_light_level light = {1111, 399};
static const heif_mastering_display_colour_volume volume = {
    {8500, 6550, 35400}, {39850, 2300, 14600}, 15635, 16450, 10000000, 25};
static const heif_ambient_viewing_environment ambient = {100000, 15635, 16450};

static void failure(const char *name, heif_error e) {
    assert(e.code != heif_error_Ok);
    printf("%s %d/%d\n", name, e.code, e.subcode);
}

static uint64_t checksum(const heif_image *image, heif_channel plane, int channels) {
    size_t stride = 0;
    const uint8_t *data = heif_image_get_plane_readonly2(image, plane, &stride);
    int w = heif_image_get_width(image, plane), h = heif_image_get_height(image, plane);
    assert(w > 0 && h > 0 && data && stride >= (size_t)(w * channels));
    uint64_t value = UINT64_C(14695981039346656037);
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w * channels; x++)
            value = (value ^ data[stride * y + x]) * UINT64_C(1099511628211);
    return value;
}

static void color(const heif_image_handle *h, const heif_image *img) {
    uint8_t data[sizeof icc + 1] = {0};
    data[sizeof icc] = 42;
    heif_color_profile_nclx *n = NULL;
    heif_content_light_level l;
    heif_mastering_display_colour_volume v;
    heif_ambient_viewing_environment a;
    uint32_t white;
    if (h) {
        assert(heif_image_handle_get_color_profile_type(h) == heif_color_profile_type_prof);
        assert(heif_image_handle_get_raw_color_profile_size(h) == sizeof icc);
        OK(heif_image_handle_get_raw_color_profile(h, data));
        OK(heif_image_handle_get_nclx_color_profile(h, &n));
        assert(heif_image_handle_has_content_light_level(h));
        assert(heif_image_handle_has_mastering_display_colour_volume(h));
        assert(heif_image_handle_has_ambient_viewing_environment(h));
        assert(heif_image_handle_has_nominal_diffuse_white_luminance(h));
        assert(heif_image_handle_get_content_light_level(h, NULL));
        assert(heif_image_handle_get_mastering_display_colour_volume(h, NULL));
        assert(heif_image_handle_get_ambient_viewing_environment(h, NULL));
        assert(heif_image_handle_get_content_light_level(h, &l));
        assert(heif_image_handle_get_mastering_display_colour_volume(h, &v));
        assert(heif_image_handle_get_ambient_viewing_environment(h, &a));
        white = heif_image_handle_get_nominal_diffuse_white_luminance(h);
    } else {
        assert(heif_image_get_color_profile_type(img) == heif_color_profile_type_prof);
        assert(heif_image_get_raw_color_profile_size(img) == sizeof icc);
        OK(heif_image_get_raw_color_profile(img, data));
        if (heif_image_get_colorspace(img) == heif_colorspace_RGB) {
            failure("converted-no-nclx", heif_image_get_nclx_color_profile(img, &n));
            assert(!n);
        } else {
            OK(heif_image_get_nclx_color_profile(img, &n));
        }
        assert(heif_image_has_content_light_level(img));
        assert(heif_image_has_mastering_display_colour_volume(img));
        assert(heif_image_has_ambient_viewing_environment(img));
        assert(heif_image_has_nominal_diffuse_white_luminance(img));
        heif_image_get_content_light_level(img, &l);
        heif_image_get_mastering_display_colour_volume(img, &v);
        assert(heif_image_get_ambient_viewing_environment(img, &a));
        white = heif_image_get_nominal_diffuse_white_luminance(img);
    }
    assert(!memcmp(data, icc, sizeof icc) && data[sizeof icc] == 42);
    assert(!memcmp(&l, &light, sizeof light) && !memcmp(&v, &volume, sizeof volume));
    assert(!memcmp(&a, &ambient, sizeof ambient) && white == 203);
    printf("profile %s %d/%d/%d/%d %u %u %u %u\n", h ? "handle" : "image", n ? (int)n->color_primaries : -1,
           n ? (int)n->transfer_characteristics : -1, n ? (int)n->matrix_coefficients : -1,
           n ? (int)n->full_range_flag : -1, l.max_content_light_level, v.max_display_mastering_luminance,
           a.ambient_illumination, white);
    heif_nclx_color_profile_free(n);
}

static const heif_encoder_descriptor *external = NULL;
static void plugin_init(const char *path, int writing, const heif_plugin_info **plugin) {
    const heif_encoder_descriptor *before[16], *after[16];
    int n = heif_get_encoder_descriptors(heif_compression_AV1, NULL, before, 16);
    OK(heif_load_plugin(path, plugin));
    if (writing) {
        assert(heif_get_encoder_descriptors(heif_compression_AV1, NULL, after, 16) == n + 1);
        for (int i = 0; i <= n; i++) {
            int seen = 0;
            for (int j = 0; j < n; j++)
                seen |= before[j] == after[i];
            if (!seen)
                external = after[i];
        }
        assert(external && !strcmp(heif_encoder_descriptor_get_id_name(external), "aom"));
    } else {
        assert((*plugin)->type == heif_plugin_type_decoder);
    }
}

static heif_encoder *encoder(heif_context *ctx, int avif) {
    heif_compression_format fmt = avif ? heif_compression_AV1 : heif_compression_HEVC;
    const char *name = avif ? "aom" : "x265";
    const heif_encoder_descriptor *d = NULL, *legacy = NULL;
    assert(heif_have_encoder_for_format(fmt));
    assert(!heif_get_encoder_descriptors(fmt, "missing", NULL, 0));
    assert(heif_get_encoder_descriptors(fmt, name, &d, 1) == 1);
    assert(heif_context_get_encoder_descriptors(ctx, fmt, name, &legacy, 1) == 1);
    assert(!strcmp(heif_encoder_descriptor_get_id_name(legacy), name));
    heif_encoder *e = NULL, *other = NULL;
    OK(heif_context_get_encoder(ctx, external ? external : d, &e));
    OK(heif_context_get_encoder_for_format(ctx, fmt, &other));
    int before = -1, quality = -1, lossless = -1;
    OK(heif_encoder_get_parameter_integer(other, "quality", &before));
    OK(heif_encoder_set_parameter_integer(e, "quality", 77));
    failure("invalid-quality", heif_encoder_set_parameter_integer(e, "quality", 101));
    OK(heif_encoder_get_parameter_integer(e, "quality", &quality));
    assert(quality == 77);
    OK(heif_encoder_set_parameter_boolean(e, "lossless", 1));
    OK(heif_encoder_get_parameter_boolean(e, "lossless", &lossless));
    assert(lossless);
    OK(heif_encoder_set_parameter(e, "lossless", "false"));
    OK(heif_encoder_set_parameter_string(e, "chroma", "420"));
    failure("invalid-chroma", heif_encoder_set_parameter_string(e, "chroma", "123"));
    char text[12];
    OK(heif_encoder_get_parameter_string(e, "chroma", text, sizeof text));
    assert(!strcmp(text, "420"));
    OK(heif_encoder_get_parameter(e, "lossless", text, sizeof text));
    OK(heif_encoder_get_parameter_integer(other, "quality", &quality));
    assert(before == quality);
    heif_encoder_release(other);
    printf("encoder %s %d %s\n", name, quality, text);
    if (avif) {
        OK(heif_encoder_set_parameter(e, "speed", "6"));
        OK(heif_encoder_set_parameter(e, "threads", "1"));
    } else {
        OK(heif_encoder_set_parameter(e, "preset", "fast"));
        OK(heif_encoder_set_parameter(e, "x265:pools", "none"));
        OK(heif_encoder_set_parameter(e, "x265:frame-threads", "1"));
    }
    return e;
}

static heif_image *picture(int width, int height, int channels) {
    heif_image *img = NULL;
    heif_channel plane = channels == 1 ? heif_channel_Y : heif_channel_interleaved;
    heif_chroma chroma = channels == 1   ? heif_chroma_monochrome
                         : channels == 3 ? heif_chroma_interleaved_RGB
                                         : heif_chroma_interleaved_RGBA;
    OK(heif_image_create(width, height, channels == 1 ? heif_colorspace_monochrome : heif_colorspace_RGB,
                         chroma, &img));
    OK(heif_image_add_plane(img, plane, width, height, 8));
    size_t stride = 0;
    uint8_t *data = heif_image_get_plane2(img, plane, &stride);
    fill(data, stride, width, height, channels);
    if (channels == 1)
        for (int y = 0; y < height; ++y)
            for (int x = 0; x < width; ++x)
                data[y * stride + x] = (x + 2 * y) % 3 == 1 ? 128 : 127;
    return img;
}

static const int32_t points[] = {-2, 3, 4, 6, 12, 20, 2, 9};
static void add_shapes(heif_image_handle *h, heif_item_id mask_id) {
    heif_region_item *r = NULL;
    OK(heif_image_handle_add_region_item(h, 36, 21, &r));
    OK(heif_region_item_add_region_point(r, -3, 14, NULL));
    OK(heif_region_item_add_region_rectangle(r, 2, -8, 9, 13, NULL));
    OK(heif_region_item_add_region_ellipse(r, 11, 13, 9, 4, NULL));
    OK(heif_region_item_add_region_polygon(r, points, 4, NULL));
    OK(heif_region_item_add_region_polyline(r, points, 3, NULL));
    heif_region *bad = NULL;
    failure("negative-points", heif_region_item_add_region_polygon(r, points, -1, &bad));
    assert(!bad);
    failure("missing-points", heif_region_item_add_region_polyline(r, NULL, 2, &bad));
    assert(!bad);
    heif_region_item_release(r);
    OK(heif_image_handle_add_region_item(h, 72, 64, &r));
    const uint8_t bits[] = {0xc4, 0x56, 0xf0, 0xff};
    failure("short-mask", heif_region_item_add_region_inline_mask_data(r, 0, 0, 7, 3, bits, 2, &bad));
    failure("long-mask", heif_region_item_add_region_inline_mask_data(r, 0, 0, 7, 3, bits, 4, &bad));
    OK(heif_region_item_add_region_inline_mask_data(r, -3, 4, 7, 3, bits, 3, NULL));
    heif_image *mask = picture(6, 3, 1);
    OK(heif_region_item_add_region_inline_mask(r, 2, 3, 5, 2, mask, NULL));
    OK(heif_region_item_add_region_inline_mask(r, 4, 9, 9, 4, mask, NULL));
    heif_image_release(mask);
    OK(heif_region_item_add_region_referenced_mask(r, 3, -2, 32, 24, mask_id, NULL));
    heif_region_item_release(r);
}

static void shape(heif_region *r, heif_item_id target) {
    int32_t x = 0, y = 0;
    uint32_t w = 0, h = 0;
    double u = 0, v = 0, a = 0, b = 0, coords[8] = {0};
    int ty = heif_region_get_type(r);
    switch (ty) {
    case heif_region_type_point:
        OK(heif_region_get_point_transformed(r, UINT32_MAX, &u, &v));
        assert(u == -3 && v == 14);
        OK(heif_region_get_point_transformed(r, target, &u, &v));
        failure("wrong-type", heif_region_get_rectangle(r, &x, &y, &w, &h));
        break;
    case heif_region_type_rectangle:
        OK(heif_region_get_rectangle(r, &x, &y, &w, &h));
        OK(heif_region_get_rectangle_transformed(r, target, &u, &v, &a, &b));
        break;
    case heif_region_type_ellipse:
        OK(heif_region_get_ellipse(r, &x, &y, &w, &h));
        OK(heif_region_get_ellipse_transformed(r, target, &u, &v, &a, &b));
        break;
    case heif_region_type_polygon:
        assert(heif_region_get_polygon_num_points(r) == 4);
        OK(heif_region_get_polygon_points_transformed(r, target, coords));
        break;
    case heif_region_type_polyline:
        assert(heif_region_get_polyline_num_points(r) == 3);
        OK(heif_region_get_polyline_points_transformed(r, target, coords));
        break;
    case heif_region_type_inline_mask:
    case heif_region_type_referenced_mask: {
        heif_image *mask = NULL;
        OK(heif_region_get_mask_image(r, &x, &y, &w, &h, &mask));
        printf("mask %d %d %016llx\n", heif_image_get_width(mask, heif_channel_Y),
               heif_image_get_height(mask, heif_channel_Y),
               (unsigned long long)checksum(mask, heif_channel_Y, 1));
        heif_image_release(mask);
        break;
    }
    default:
        abort();
    }
    printf("region %d %d %d %u %u %.6f %.6f %.6f %.6f", ty, x, y, w, h, u, v, a, b);
    for (int i = 0; i < 8; i++)
        printf(" %.6f", coords[i]);
    putchar('\n');
}

static void shapes(heif_context *c, heif_image_handle *h) {
    heif_item_id id = heif_image_handle_get_item_id(h), ids[3] = {0, 0, 0};
    heif_region_item *r = NULL;
    failure("missing-region", heif_context_get_region_item(c, id, &r));
    assert(heif_image_handle_get_number_of_region_items(h) == 2);
    assert(heif_image_handle_get_list_of_region_item_ids(h, ids, 1) == 1 && !ids[1]);
    assert(heif_image_handle_get_list_of_region_item_ids(h, ids, 3) == 2 && !ids[2]);
    for (int i = 0; i < 2; ++i) {
        OK(heif_context_get_region_item(c, ids[i], &r));
        assert(heif_region_item_get_id(r) == ids[i]);
        int count = heif_region_item_get_number_of_regions(r);
        heif_region *list[6] = {NULL};
        assert(count == (i ? 4 : 5));
        assert(heif_region_item_get_list_of_regions(r, list, 1) == 1 && !list[1]);
        heif_region_release(list[0]);
        assert(heif_region_item_get_list_of_regions(r, list, 6) == count && !list[count]);
        heif_region_item_release(r);
        for (int j = 0; j < count; ++j) {
            shape(list[j], id);
            heif_region_release(list[j]);
        }
    }
}

static heif_error callback(heif_context *ctx, const void *data, size_t n, void *user) {
    assert(ctx && data && n > 16);
    if (!user) {
        heif_error failed = {heif_error_Encoding_error, heif_suberror_Cannot_write_output_data, "stop"};
        return failed;
    }
    assert(fwrite(data, 1, n, (FILE *)user) == n);
    heif_error ok = {heif_error_Ok, heif_suberror_Unspecified, "Success"};
    return ok;
}

static void write_case(const char *path, int avif) {
    heif_context *ctx = heif_context_alloc();
    heif_region_item *none = NULL;
    failure("empty-context-region", heif_context_get_region_item(ctx, 1, &none));
    heif_context_set_major_brand(ctx, TAG("mif1"));
    heif_context_add_compatible_brand(ctx, TAG("geo1"));
    heif_context_add_compatible_brand(ctx, TAG("geo1"));
    heif_context_set_unif(ctx, 1);
    heif_encoder *e = encoder(ctx, avif);
    heif_image *rgb = picture(64, 64, 3);
    heif_item_id ids[2];
    for (int i = 0; i < 2; i++) {
        heif_image_handle *layer = NULL;
        OK(heif_context_encode_image(ctx, rgb, e, NULL, &layer));
        ids[i] = heif_image_handle_get_item_id(layer);
        heif_image_handle_release(layer);
    }
    heif_image_release(rgb);
    int32_t offsets[] = {-3, 0, 23, -4};
    uint16_t bg[] = {0, 65535, 0, 65535};
    heif_image_handle *overlay = NULL;
    OK(heif_context_add_overlay_image(ctx, 80, 64, 2, ids, offsets, bg, &overlay));
    OK(heif_context_set_primary_image(ctx, overlay));
    printf("overlay %u\n", heif_image_handle_get_item_id(overlay));
    heif_image_handle_release(overlay);
    heif_image *mask = picture(64, 64, 1);
    heif_image_handle *mh = NULL;
    if (external) {
        heif_encoder *hevc = NULL;
        OK(heif_context_get_encoder_for_format(ctx, heif_compression_HEVC, &hevc));
        OK(heif_encoder_set_parameter(hevc, "x265:pools", "none"));
        OK(heif_encoder_set_parameter(hevc, "x265:frame-threads", "1"));
        OK(heif_context_encode_image(ctx, mask, hevc, NULL, &mh));
        heif_encoder_release(hevc);
    } else {
        OK(heif_context_encode_image(ctx, mask, e, NULL, &mh));
    }
    heif_image_release(mask);
    heif_item_id mid = heif_image_handle_get_item_id(mh);
    heif_image_handle_release(mh);
    heif_image *rgba = picture(72, 64, 4);
    OK(heif_image_set_raw_color_profile(rgba, "prof", icc, sizeof icc));
    heif_color_profile_nclx *n = heif_nclx_color_profile_alloc();
    assert(n);
    OK(heif_nclx_color_profile_set_color_primaries(n, 1));
    OK(heif_nclx_color_profile_set_transfer_characteristics(n, 13));
    OK(heif_nclx_color_profile_set_matrix_coefficients(n, 6));
    n->full_range_flag = avif == 1;
    heif_encoding_options *o = heif_encoding_options_alloc();
    assert(o);
    o->output_nclx_profile = n;
    o->save_two_colr_boxes_when_ICC_and_nclx_available = 1;
    o->image_orientation = heif_orientation_rotate_90_cw_then_flip_horizontally;
    heif_image_handle *h = NULL;
    OK(heif_context_encode_image(ctx, rgba, e, o, &h));
    heif_nclx_color_profile_free(n);
    heif_encoding_options_free(o);
    heif_encoder_release(e);
    heif_image_release(rgba);
    OK(heif_context_set_primary_image(ctx, h));
    const uint8_t crop[] = {0, 0, 0, 56, 0, 0, 0, 1, 0, 0, 0, 48, 0, 0, 0, 1,
                            0, 0, 0, 1,  0, 0, 0, 1, 0, 0, 0, 0,  0, 0, 0, 1};
    OK(heif_item_add_raw_property(ctx, heif_image_handle_get_item_id(h), TAG("clap"), NULL, crop, sizeof crop,
                                  0, NULL));
    heif_image_handle_set_content_light_level(h, &light);
    heif_image_handle_set_mastering_display_colour_volume(h, &volume);
    heif_image_handle_set_ambient_viewing_environment(h, &ambient);
    heif_image_handle_set_nominal_diffuse_white_luminance(h, 203);
    heif_image_handle_set_content_light_level(h, NULL);
    heif_image_handle_set_mastering_display_colour_volume(h, NULL);
    heif_image_handle_set_ambient_viewing_environment(h, NULL);
    heif_content_light_level another = {123, 5};
    heif_mastering_display_colour_volume vx = volume;
    vx.white_point_y = 9600;
    heif_ambient_viewing_environment ax = ambient;
    ax.ambient_illumination = 4321;
    heif_image_handle_set_content_light_level(h, &another);
    heif_image_handle_set_mastering_display_colour_volume(h, &vx);
    heif_image_handle_set_ambient_viewing_environment(h, &ax);
    heif_image_handle_set_nominal_diffuse_white_luminance(h, 100);
    heif_writer writer = {1, callback};
    failure("write-stopped", heif_context_write(ctx, &writer, NULL));
    add_shapes(h, mid);
    FILE *f = fopen(path, "wb");
    assert(f);
    OK(heif_context_write(ctx, &writer, f));
    assert(fclose(f) == 0);
    heif_image_handle_release(h);
    heif_context_free(ctx);
}

// The upstream authoring API accepts short paths in memory, but its
// parser rejects them. Exercise these objects only after serialization.
static void short_paths(heif_context *ctx, heif_image_handle *h) {
    OK(heif_image_handle_add_region_item(h, 40, 60, NULL));
    heif_item_id ids[3];
    assert(heif_image_handle_get_list_of_region_item_ids(h, ids, 3) == 3);
    heif_region_item *r = NULL;
    OK(heif_context_get_region_item(ctx, ids[2], &r));
    heif_region_item *unchanged = r;
    failure("unknown-region", heif_context_get_region_item(ctx, UINT32_MAX, &unchanged));
    assert(unchanged == r);
    for (int count = 0; count < 3; count++) {
        heif_region *p = NULL;
        OK(heif_region_item_add_region_polygon(r, count ? points : NULL, count, &p));
        assert(heif_region_get_polygon_num_points(p) == count);
        heif_region_release(p);
        OK(heif_region_item_add_region_polyline(r, count ? points : NULL, count, &p));
        assert(heif_region_get_polyline_num_points(p) == count);
        heif_region_release(p);
    }
    printf("short-paths %d\n", heif_region_item_get_number_of_regions(r));
    heif_region_item_release(r);
}

static void read_case(const char *path, int plugin) {
    uint8_t header[128];
    FILE *f = fopen(path, "rb");
    assert(f && fread(header, 1, sizeof header, f) == sizeof header);
    fclose(f);
    assert(heif_read_main_brand(header, sizeof header) == TAG("mif1"));
    assert(heif_has_compatible_brand(header, sizeof header, "geo1") == 1);
    assert(heif_has_compatible_brand(header, sizeof header, "unif") == 1);
    heif_brand2 *brands = NULL;
    int count = 0, found = 0;
    OK(heif_list_compatible_brands(header, sizeof header, &brands, &count));
    for (int i = 0; i < count; i++)
        found += brands[i] == TAG("geo1");
    assert(found == 1);
    heif_free_list_of_compatible_brands(brands);
#ifdef __cplusplus
    heif::Context owner;
    owner.read_from_file(path);
    auto main = owner.get_primary_image_handle();
    heif_context *ctx = heif_image_handle_get_context(main.get_raw_image_handle());
#else
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, path, NULL));
#endif
    heif_image_handle *h = NULL;
    OK(heif_context_get_image_handle(ctx, 3, &h));
    assert(heif_image_handle_get_width(h) == 80 && heif_image_handle_get_height(h) == 64);
    assert(!heif_image_handle_get_content_light_level(h, NULL));
    assert(!heif_image_handle_get_mastering_display_colour_volume(h, NULL));
    assert(!heif_image_handle_get_ambient_viewing_environment(h, NULL));
    heif_image *overlay = NULL;
    OK(heif_decode_image(h, &overlay, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, NULL));
    printf("overlay-rgba %016llx\n", (unsigned long long)checksum(overlay, heif_channel_interleaved, 4));
    heif_image_release(overlay);
    heif_image_handle_release(h);
    OK(heif_context_get_primary_image_handle(ctx, &h));
    assert(heif_image_handle_has_alpha_channel(h));
    assert(heif_image_handle_get_width(h) == 48 && heif_image_handle_get_height(h) == 56);
    printf("primary %u %dx%d %d\n", heif_image_handle_get_item_id(h), heif_image_handle_get_width(h),
           heif_image_handle_get_height(h), heif_image_handle_has_alpha_channel(h));
    color(h, NULL);
    shapes(ctx, h);
    heif_image *img = NULL;
    heif_decoding_options *opt = heif_decoding_options_alloc();
    if (plugin)
        opt->decoder_id = "aom";
    opt->ignore_transformations = 1;
    OK(heif_decode_image(h, &img, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, opt));
    assert(heif_image_get_width(img, heif_channel_interleaved) == 72);
    assert(heif_image_get_height(img, heif_channel_interleaved) == 64);
    printf("stored %016llx\n", (unsigned long long)checksum(img, heif_channel_interleaved, 4));
    heif_image_release(img);
    img = NULL;
    opt->ignore_transformations = 0;
    opt->output_image_nclx_profile_passthrough = 1;
    OK(heif_decode_image(h, &img, heif_colorspace_YCbCr, heif_chroma_420, opt));
    color(NULL, img);
    printf("planes %016llx %016llx %016llx %016llx\n", (unsigned long long)checksum(img, heif_channel_Y, 1),
           (unsigned long long)checksum(img, heif_channel_Cb, 1),
           (unsigned long long)checksum(img, heif_channel_Cr, 1),
           (unsigned long long)checksum(img, heif_channel_Alpha, 1));
    heif_image_release(img);
    img = NULL;
    opt->output_image_nclx_profile_passthrough = 0;
    OK(heif_decode_image(h, &img, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, opt));
    heif_decoding_options_free(opt);
    short_paths(ctx, h);
    heif_image_handle_release(h);
    heif_context_free(ctx);
    color(NULL, img);
    printf("rgba %016llx\n", (unsigned long long)checksum(img, heif_channel_interleaved, 4));
    heif_image_release(img);
}

int main(int argc, char **argv) {
    assert(argc == 5 || argc == 6);
    init(argv[1]);
    int writing = !strcmp(argv[2], "write");
    void *anchor = NULL;
    const heif_plugin_info *plugin = NULL;
    if (argc == 6) {
        anchor = dlopen(argv[5], RTLD_NOW);
        assert(anchor);
        plugin_init(argv[5], writing, &plugin);
    }
    if (writing)
        write_case(argv[3], atoi(argv[4]));
    else if (!strcmp(argv[2], "read"))
        read_case(argv[3], plugin != NULL);
    else
        return 2;
    if (plugin)
        OK(heif_unload_plugin(plugin));
    heif_deinit();
    if (anchor)
        dlclose(anchor);
    return 0;
}
