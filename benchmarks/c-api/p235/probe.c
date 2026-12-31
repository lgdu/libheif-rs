// SPDX-License-Identifier: LGPL-3.0-or-later
// One executable, one public-header contract, one library at a time.
#include "../author.h"
#include <libheif/heif_entity_groups.h>
#include <libheif/heif_sequences.h>
#include <libheif/heif_regions.h>
#include <inttypes.h>

enum { bound = 256 };
static uint64_t hash(uint64_t start, const void *data, size_t n) {
    const uint8_t *p = data;
    for (size_t k = 0; k < n; ++k)
        start = (start ^ p[k]) * UINT64_C(1099511628211);
    return start;
}
static const uint64_t base = UINT64_C(14695981039346656037);
static void status(heif_error e) { printf("%d/%d", e.code, e.subcode); }
static void ids(int count, const heif_item_id *list) {
    assert(count >= 0 && count <= bound);
    for (int i = 0; i < count; ++i)
        printf("%s%u", i ? " " : "", list[i]);
}

static void info(heif_context *c) {
    heif_item_id primary = 0, list[bound];
    heif_error e = heif_context_get_primary_image_ID(c, &primary);
    status(e);
    printf(",%u,", primary);
    int n = heif_context_get_list_of_top_level_image_IDs(c, list, bound);
    assert(n == heif_context_get_number_of_top_level_images(c));
    ids(n, list);
    putchar(',');
    n = heif_context_get_list_of_item_IDs(c, list, bound);
    assert(n == heif_context_get_number_of_items(c));
    ids(n, list);
}
static void timeline(heif_context *c, unsigned id) {
    heif_track *t = heif_context_get_track(c, id);
    assert(t && heif_track_get_id(t) == id);
    heif_decoding_options *o = heif_decoding_options_alloc();
    o->num_codec_threads = 1;
    for (int i = 0; i < 8; ++i) {
        heif_image *img = NULL;
        heif_error e =
            heif_track_decode_next_image(t, &img, heif_colorspace_undefined, heif_chroma_undefined, o);
        status(e);
        if (e.code || !img)
            break;
        heif_content_light_level cl = {0};
        if (heif_image_has_content_light_level(img))
            heif_image_get_content_light_level(img, &cl);
        printf(".%u.%u,", cl.max_content_light_level, cl.max_pic_average_light_level);
        heif_image_release(img);
    }
    heif_decoding_options_free(o);
    heif_track_release(t);
}

static void icc_field(heif_context *c, unsigned id) {
    heif_image_handle *h = NULL;
    OK(heif_context_get_image_handle(c, id, &h));
    size_t n = heif_image_handle_get_raw_color_profile_size(h);
    uint8_t profile[16384];
    assert(n < sizeof profile);
    if (n)
        OK(heif_image_handle_get_raw_color_profile(h, profile));
    printf("%zu,%016" PRIx64, n, hash(base, profile, n));
    heif_image_handle_release(h);
}

static void light(heif_context *c, unsigned id) {
    heif_image_handle *h = NULL;
    OK(heif_context_get_image_handle(c, id, &h));
    heif_content_light_level l = {0};
    heif_mastering_display_colour_volume m = {0};
    heif_ambient_viewing_environment a = {0};
    int stored = heif_image_handle_get_content_light_level(h, &l);
    int display = heif_image_handle_get_mastering_display_colour_volume(h, &m);
    int ambient = heif_image_handle_get_ambient_viewing_environment(h, &a);
    printf("%d.%u.%u,%d.%u.%u,%d.%u.%u.%u,%u", stored, l.max_content_light_level,
           l.max_pic_average_light_level, display, m.max_display_mastering_luminance,
           m.min_display_mastering_luminance, ambient, a.ambient_illumination, a.ambient_light_x,
           a.ambient_light_y, heif_image_handle_get_nominal_diffuse_white_luminance(h));
    heif_image_handle_release(h);
}

static void item(heif_context *c, unsigned id, int raw) {
    const char *name = heif_item_get_item_name(c, id);
    char *lang = NULL;
    heif_error le = heif_item_get_property_extended_language(c, id, &lang);
    const char *type = heif_item_get_mime_item_content_type(c, id);
    const char *coding = heif_item_get_mime_item_content_encoding(c, id);
    const char *uri_type = heif_item_get_uri_item_uri_type(c, id);
    printf("%08x,%d,%s,%s,%s,%s,", heif_item_get_item_type(c, id), heif_item_is_item_hidden(c, id),
           name ? name : "-", type ? type : "-", coding ? coding : "-", uri_type ? uri_type : "-");
    status(le);
    printf(",%s,", lang ? lang : "-");
    if (lang)
        heif_string_release(lang);
    uint8_t *data = NULL;
    size_t n = 0;
    enum heif_metadata_compression compression = heif_metadata_compression_off;
    heif_error e = heif_item_get_item_data(c, id, raw ? &compression : NULL, &data, &n);
    status(e);
    if (!e.code) {
        assert(n < 1 << 24 && (!n || data));
        printf(",%d,%zu,%016" PRIx64, raw ? (int)compression : -1, n, hash(base, data, n));
        if (data)
            heif_release_item_data(c, &data);
    } else
        printf(",,,");
}

static void props(heif_context *c, unsigned id) {
    heif_property_id list[bound];
    int n = heif_item_get_properties_of_type(c, id, heif_item_property_type_invalid, list, bound);
    for (int i = 0; i < n; ++i) {
        uint32_t kind = heif_item_get_property_type(c, id, list[i]);
        printf("%s%u.%08x", i ? " " : "", list[i], kind);
        if (kind == TAG("uuid") || kind == TAG("q235")) {
            size_t size = 0;
            OK(heif_item_get_property_raw_size(c, id, list[i], &size));
            assert(size && size < 4096);
            uint8_t data[4096];
            OK(heif_item_get_property_raw_data(c, id, list[i], data));
            printf(".%zu.%016" PRIx64, size, hash(base, data, size));
        }
    }
}

static void groups(heif_context *c, unsigned id, const char *type) {
    int n = 0;
    heif_entity_group *g = heif_context_get_entity_groups(c, strlen(type) == 4 ? TAG(type) : 0, id, &n);
    assert(n >= 0 && n < bound);
    for (int i = 0; i < n; ++i) {
        printf("%s%08x.%u.", i ? "|" : "", g[i].entity_group_type, g[i].entity_group_id);
        ids(g[i].num_entities, g[i].entities);
    }
    if (g)
        heif_entity_groups_release(g, n);
}
static void refs(heif_context *c, unsigned id) {
    for (int i = 0; i < bound; ++i) {
        uint32_t type = 0;
        heif_item_id *v = NULL;
        size_t n = heif_context_get_item_references(c, id, i, &type, &v);
        if (!n)
            return;
        printf("%s%08x.", i ? "|" : "", type);
        ids((int)n, v);
        heif_release_item_references(c, &v);
    }
    abort();
}

static void planes(heif_image *img, const char *out) {
    FILE *fp = out ? fopen(out, "wb") : NULL;
    assert(!out || fp);
    const heif_channel chs[] = {heif_channel_Y,     heif_channel_Cb,         heif_channel_Cr,
                                heif_channel_R,     heif_channel_G,          heif_channel_B,
                                heif_channel_Alpha, heif_channel_interleaved};
    for (size_t i = 0; i < sizeof chs / sizeof chs[0]; ++i) {
        heif_channel ch = chs[i];
        if (!heif_image_has_channel(img, ch))
            continue;
        size_t stride = 0;
        const uint8_t *p = heif_image_get_plane_readonly2(img, ch, &stride);
        int w = heif_image_get_width(img, ch), h = heif_image_get_height(img, ch);
        int bits = heif_image_get_bits_per_pixel(img, ch);
        assert(w > 0 && h > 0 && bits > 0 && bits <= 64 && bits % 8 == 0 && p);
        size_t bytes = (size_t)w * (bits / 8);
        assert(bytes <= stride);
        uint64_t sum = base;
        for (int y = 0; y < h; ++y) {
            sum = hash(sum, p + y * stride, bytes);
            if (fp)
                assert(fwrite(p + y * stride, 1, bytes, fp) == bytes);
        }
        printf(" %d.%d.%d.%d.%d.%016" PRIx64, ch, w, h, bits, heif_image_get_bits_per_pixel_range(img, ch),
               sum);
    }
    if (fp)
        assert(!fclose(fp));
}

static void tiles(heif_context *c, unsigned id, int argc, char **argv) {
    heif_image_handle *h = NULL;
    OK(heif_context_get_image_handle(c, id, &h));
    if (argc > 7)
        heif_context_get_security_limits(c)->max_number_of_tiles = atoi(argv[7]);
    heif_image_tiling t = {0};
    heif_error e = heif_image_handle_get_image_tiling(h, 1, &t);
    status(e);
    if (!e.code) {
        printf(",%u.%u.%u.%u.%u.%u.%u", t.num_columns, t.num_rows, t.tile_width, t.tile_height,
               t.image_width, t.image_height, t.number_of_extra_dimensions);
        assert(t.number_of_extra_dimensions <= 8);
        for (unsigned j = 0; j < t.number_of_extra_dimensions; ++j)
            printf(".%u", t.extra_dimension_size[j]);
    }
    if (!e.code && argc > 6) {
        heif_image *img = NULL;
        heif_decoding_options *o = heif_decoding_options_alloc();
        o->num_codec_threads = 1;
        int full = !strcmp(argv[3], "tile444");
        e = heif_image_handle_decode_image_tile(h, &img, heif_colorspace_YCbCr,
                                                full ? heif_chroma_444 : heif_chroma_420, o, atoi(argv[5]),
                                                atoi(argv[6]));
        heif_decoding_options_free(o);
        putchar(',');
        status(e);
        if (!e.code) {
            putchar(',');
            planes(img, argc > 8 ? argv[8] : NULL);
            heif_image_release(img);
        }
    }
    heif_image_handle_release(h);
}

static void decode(heif_context *c, unsigned id, int argc, char **argv) {
    heif_image_handle *h = NULL;
    heif_error e =
        id ? heif_context_get_image_handle(c, id, &h) : heif_context_get_primary_image_handle(c, &h);
    status(e);
    if (e.code)
        return;
    heif_colorspace space = heif_colorspace_undefined;
    heif_chroma chroma = heif_chroma_undefined;
    heif_error pref = heif_image_handle_get_preferred_decoding_colorspace(h, &space, &chroma);
    printf(",%d.%d.%d.%d.%d.%d.%d,", heif_image_handle_get_ispe_width(h),
           heif_image_handle_get_ispe_height(h), heif_image_handle_get_width(h),
           heif_image_handle_get_height(h), heif_image_handle_get_luma_bits_per_pixel(h),
           heif_image_handle_has_alpha_channel(h), heif_image_handle_is_premultiplied_alpha(h));
    status(pref);
    printf(",%d.%d,", space, chroma);
    heif_decoding_options *o = heif_decoding_options_alloc();
    assert(o && argc >= 9);
    o->strict_decoding = atoi(argv[5]) & 1;
    o->autocorrect_broken_input = (atoi(argv[5]) >> 1) & 1;
    o->ignore_transformations = atoi(argv[6]);
    o->num_codec_threads = 1;
    heif_image *img = NULL;
    e = heif_decode_image(h, &img, (heif_colorspace)atoi(argv[7]), (heif_chroma)atoi(argv[8]), o);
    heif_decoding_options_free(o);
    heif_image_handle_release(h);
    status(e);
    if (!e.code) {
        printf(",%d.%d.%d,", heif_image_get_colorspace(img), heif_image_get_chroma_format(img),
               heif_image_is_premultiplied_alpha(img));
        heif_error warnings[bound];
        int n = heif_image_get_decoding_warnings(img, 0, warnings, bound);
        assert(n >= 0 && n <= bound);
        for (int i = 0; i < n; ++i) {
            if (i)
                putchar(' ');
            status(warnings[i]);
        }
        putchar(',');
        planes(img, argc > 9 ? argv[9] : NULL);
        heif_image_release(img);
    }
}

static void choose(heif_context *c, unsigned id) {
    heif_image_handle *old = NULL, *next = NULL, *actual = NULL;
    OK(heif_context_get_primary_image_handle(c, &old));
    OK(heif_context_get_image_handle(c, id, &next));
    for (int i = 0; i < 3; ++i) {
        heif_image_handle *h = i == 1 ? old : next;
        heif_error e = heif_context_set_primary_image(c, h);
        status(e);
        unsigned current;
        OK(heif_context_get_primary_image_ID(c, &current));
        OK(heif_context_get_primary_image_handle(c, &actual));
        assert(current == heif_image_handle_get_item_id(actual));
        printf(".%u.%d.%d,", current, heif_image_handle_is_primary_image(old),
               heif_image_handle_is_primary_image(next));
        heif_image_handle_release(actual);
    }
    heif_image_handle_release(old);
    heif_image_handle_release(next);
    info(c);
}

static void relations(heif_context *c, unsigned id, int filter) {
    heif_image_handle *parent = NULL;
    OK(heif_context_get_image_handle(c, id, &parent));
    unsigned list[bound];
    int n = heif_image_handle_get_list_of_thumbnail_IDs(parent, list, bound);
    assert(n == heif_image_handle_get_number_of_thumbnails(parent));
    for (int i = 0; i < n; ++i) {
        heif_image_handle *thumb = NULL;
        OK(heif_image_handle_get_thumbnail(parent, list[i], &thumb));
        printf("%s%u.%d.%d", i ? " " : "", list[i], heif_image_handle_get_width(thumb),
               heif_image_handle_get_height(thumb));
        heif_image_handle_release(thumb);
    }
    putchar(',');
    n = heif_image_handle_get_list_of_auxiliary_image_IDs(parent, filter, list, bound);
    assert(n == heif_image_handle_get_number_of_auxiliary_images(parent, filter));
    for (int i = 0; i < n; ++i) {
        heif_image_handle *aux_handle = NULL;
        const char *type = NULL;
        OK(heif_image_handle_get_auxiliary_image_handle(parent, list[i], &aux_handle));
        OK(heif_image_handle_get_auxiliary_type(aux_handle, &type));
        printf("%s%u.%s", i ? " " : "", list[i], type);
        heif_image_handle_release_auxiliary_type(aux_handle, &type);
        heif_image_handle_release(aux_handle);
    }
    putchar(',');
    n = heif_image_handle_get_list_of_depth_image_IDs(parent, list, bound);
    assert(n == heif_image_handle_get_number_of_depth_images(parent));
    for (int i = 0; i < n; ++i) {
        heif_image_handle *d = NULL;
        OK(heif_image_handle_get_depth_image_handle(parent, list[i], &d));
        printf("%s%u", i ? " " : "", list[i]);
        const heif_depth_representation_info *z = NULL;
        if (heif_image_handle_get_depth_image_representation_info(parent, list[i], &z)) {
            printf(".%d.%d%d%d%d.%.4g.%.4g.%.4g.%.4g.%u.%u.%016" PRIx64, z->depth_representation_type,
                   z->has_z_near, z->has_z_far, z->has_d_min, z->has_d_max, z->has_z_near ? z->z_near : 0,
                   z->has_z_far ? z->z_far : 0, z->has_d_min ? z->d_min : 0, z->has_d_max ? z->d_max : 0,
                   z->has_d_min ? z->disparity_reference_view : 0,
                   z->depth_nonlinear_representation_model_size,
                   hash(base, z->depth_nonlinear_representation_model,
                        z->depth_nonlinear_representation_model_size));
            heif_depth_representation_info_free(z);
        }
        heif_image_handle_release(d);
    }
    heif_image_handle_release(parent);
}

static void masks(heif_context *c, unsigned id) {
    heif_item_id list[bound];
    heif_image_handle *parent = NULL;
    OK(heif_context_get_primary_image_handle(c, &parent));
    int count = heif_image_handle_get_list_of_region_item_ids(parent, list, bound);
    ids(count, list);
    heif_image_handle_release(parent);
    heif_region_item *item = NULL;
    putchar(',');
    heif_error e = heif_context_get_region_item(c, id, &item);
    status(e);
    if (e.code)
        return;
    heif_region *regions[bound];
    int n = heif_region_item_get_list_of_regions(item, regions, bound);
    assert(n >= 0 && n <= bound);
    heif_region_item_release(item);
    for (int k = 0; k < n; ++k) {
        heif_region *r = regions[k];
        int32_t x = 0, y = 0;
        uint32_t w = 0, h = 0;
        heif_item_id mask = 0;
        if (heif_region_get_type(r) == heif_region_type_inline_mask) {
            uint8_t bits[1024];
            size_t len = heif_region_get_inline_mask_data_len(r);
            assert(len <= sizeof bits);
            OK(heif_region_get_inline_mask_data(r, &x, &y, &w, &h, bits));
            printf(",inline.%zu.%016" PRIx64, len, hash(base, bits, len));
        } else {
            OK(heif_region_get_referenced_mask_ID(r, &x, &y, &w, &h, &mask));
            printf(",ref.%u", mask);
        }
        printf(".%d.%d.%u.%u,", x, y, w, h);
        heif_image *img = NULL;
        e = heif_region_get_mask_image(r, &x, &y, &w, &h, &img);
        status(e);
        if (!e.code) {
            size_t stride = 0;
            const uint8_t *p = heif_image_get_plane_readonly2(img, heif_channel_Y, &stride);
            int cols = heif_image_get_width(img, heif_channel_Y);
            int rows = heif_image_get_height(img, heif_channel_Y);
            assert(p && cols > 0 && rows > 0 && stride >= (size_t)cols);
            uint64_t sum = base;
            for (int j = 0; j < rows; ++j)
                sum = hash(sum, p + stride * j, cols);
            printf(".%d.%d.%016" PRIx64, cols, rows, sum);
            heif_image_release(img);
        }
        heif_region_release(r);
    }
}

static void descriptions(heif_context *c, unsigned id) {
    heif_property_id list[bound];
    int n = heif_item_get_properties_of_type(c, id, heif_item_property_type_user_description, list, bound);
    assert(n >= 0 && n <= bound);
    char *lang = NULL;
    OK(heif_item_get_property_extended_language(c, id, &lang));
    printf("%s,%d", lang, n);
    heif_string_release(lang);
    for (int k = 0; k < n; ++k) {
        heif_property_user_description *d = NULL;
        OK(heif_item_get_property_user_description(c, id, list[k], &d));
        assert(d && d->version == 1);
        printf(",%s|%s|%s|%s", d->lang, d->name, d->description, d->tags);
        heif_property_user_description_release(d);
    }
}

static void attachment(heif_context *c, unsigned id, unsigned limit) {
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(c, &h));
    heif_item_id list[bound];
    int n = heif_image_handle_get_list_of_metadata_block_IDs(h, NULL, list, bound);
    assert(n == heif_image_handle_get_number_of_metadata_blocks(h, NULL));
    ids(n, list);
    const char *type = heif_image_handle_get_metadata_type(h, id);
    const char *mime = heif_image_handle_get_metadata_content_type(h, id);
    const char *uri_type = heif_image_handle_get_metadata_item_uri_type(h, id);
    printf(",%s,%s,%s,", type ? type : "-", mime ? mime : "-", uri_type ? uri_type : "-");
    heif_context_get_security_limits(c)->max_memory_block_size = limit;
    uint8_t data[16385];
    memset(data, 0x75, sizeof data);
    size_t size = heif_image_handle_get_metadata_size(h, id);
    assert(size < sizeof data);
    printf("%zu,", size);
    heif_error err = heif_image_handle_get_metadata(h, id, data);
    status(err);
    assert(data[size] == 0x75);
    if (!err.code)
        printf(",%016" PRIx64, hash(base, data, size));
    heif_image_handle_release(h);
}

static void modify(heif_context *c, unsigned id, const char *op, const char *path) {
    if (!strcmp(op, "property")) {
        const uint8_t ratio[] = {0, 0, 0, 4, 0, 0, 0, 3};
        heif_property_id index = 0;
        heif_error e = heif_item_add_raw_property(c, id, TAG("pasp"), NULL, ratio, sizeof ratio, 0, &index);
        status(e);
        printf(",%u,", index);
    } else if (!strcmp(op, "primary")) {
        heif_image_handle *h = NULL;
        heif_error e = heif_context_get_image_handle(c, id, &h);
        if (!e.code) {
            e = heif_context_set_primary_image(c, h);
            heif_image_handle_release(h);
        }
        status(e);
        putchar(',');
    } else if (!strcmp(op, "brand")) {
        heif_context_add_compatible_brand(c, TAG("q235"));
        heif_context_add_compatible_brand(c, TAG("q235"));
        heif_context_add_compatible_brand(c, TAG("s235"));
    } else
        abort();
    status(heif_context_write_to_file(c, path));
}

int main(int argc, char **argv) {
    assert(argc >= 5);
    init(argv[1]);
    heif_context *c = heif_context_alloc();
    assert(c);
    const char *op = argv[3];
    unsigned id = atoi(argv[4]);
    if (!strcmp(op, "serial") || !strcmp(op, "parallel"))
        heif_context_set_max_decoding_threads(c, !strcmp(op, "serial") ? 0 : 4);
    if (!strcmp(op, "decode") && argc > 10)
        heif_context_get_security_limits(c)->max_sequence_frames = atoi(argv[10]);
    heif_error e = heif_context_read_from_file(c, argv[2], NULL);
    status(e);
    putchar(',');
    if (!e.code) {
        if (!strcmp(op, "boxes")) {
            assert(argc >= 6);
            FILE *f = fopen(argv[5], "wb");
            assert(f);
            heif_context_debug_dump_boxes_to_file(c, fileno(f));
            assert(ftell(f) > 0);
            assert(!fclose(f));
            printf("ok");
        } else if (!strcmp(op, "masks"))
            masks(c, id);
        else if (!strcmp(op, "attachment")) {
            assert(argc >= 6);
            attachment(c, id, atoi(argv[5]));
        } else if (!strcmp(op, "descriptions"))
            descriptions(c, id);
        else if (!strcmp(op, "info"))
            info(c);
        else if (!strcmp(op, "item")) {
            assert(argc >= 7);
            heif_context_get_security_limits(c)->max_memory_block_size = strtoull(argv[6], NULL, 10);
            if (argc > 7)
                heif_context_get_security_limits(c)->max_total_memory = strtoull(argv[7], NULL, 10);
            item(c, id, atoi(argv[5]));
        } else if (!strcmp(op, "refs"))
            refs(c, id);
        else if (!strcmp(op, "props"))
            props(c, id);
        else if (!strcmp(op, "groups"))
            groups(c, id, argv[5]);
        else if (!strcmp(op, "icc"))
            icc_field(c, id);
        else if (!strcmp(op, "timeline"))
            timeline(c, id);
        else if (!strcmp(op, "light"))
            light(c, id);
        else if (!strcmp(op, "choose"))
            choose(c, id);
        else if (!strcmp(op, "relations"))
            relations(c, id, atoi(argv[5]));
        else if (!strcmp(op, "tile") || !strcmp(op, "tile444"))
            tiles(c, id, argc, argv);
        else if (!strcmp(op, "decode") || !strcmp(op, "serial") || !strcmp(op, "parallel"))
            decode(c, id, argc, argv);
        else
            modify(c, id, op, argv[5]);
    }
    putchar('\n');
    heif_context_free(c);
    heif_deinit();
    return 0;
}
