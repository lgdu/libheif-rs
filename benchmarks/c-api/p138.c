// SPDX-License-Identifier: LGPL-3.0-or-later
// One C11/C++17 source, compiled against the upstream 1.23.7 headers.
#include "derived.h"
#include <libheif/heif_entity_groups.h>
#include <libheif/heif_omaf.h>
#include <libheif/heif_plugin.h>
#include <libheif/heif_text.h>
#include <libheif/heif_uncompressed.h>
#ifdef __cplusplus
#include <libheif/heif_cxx.h>
#endif

#define RC(label, expr) do { heif_error rc_ = (expr); \
    printf("%s %d/%d\n", label, rc_.code, rc_.subcode); } while (0)

static heif_image *picture(void) {
    heif_image *img = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &img));
    OK(heif_image_add_plane(img, heif_channel_interleaved, 64, 64, 8));
    size_t stride = 0;
    uint8_t *data = heif_image_get_plane2(img, heif_channel_interleaved, &stride);
    fill(data, stride, 64, 64, 3);
    return img;
}

static void plugins(const char *file) {
    OK(heif_init(NULL));
    heif_deinit();
    const char *const *dirs = heif_get_plugin_directories();
    assert(dirs && dirs[0]);
    heif_free_plugin_directories(dirs);
    heif_decoder_plugin dec;
    heif_encoder_plugin enc;
    memset(&dec, 0, sizeof dec);
    memset(&enc, 0, sizeof enc);
    dec.plugin_api_version = enc.plugin_api_version = 99;
    RC("decoder-future", heif_register_decoder_plugin(&dec));
    RC("legacy-future", heif_register_decoder(NULL, &dec));
    RC("encoder-future", heif_register_encoder_plugin(&enc));
    const heif_decoder_descriptor *d[16] = {NULL};
    assert(heif_have_decoder_for_format(heif_compression_AV1));
    int n = heif_get_decoder_descriptors(heif_compression_AV1, d, 16);
    assert(n >= 1 && n <= 16);
    int dav1d = 0;
    for (int i = 0; i < n; ++i) {
        const char *id = heif_decoder_descriptor_get_id_name(d[i]);
        const char *name = heif_decoder_descriptor_get_name(d[i]);
        assert(id && name && *name);
        dav1d |= !strcmp(id, "dav1d");
    }
    assert(dav1d);
    // Keep a DSO reference while the upstream registry detaches descriptors.
    void *anchor = dlopen(file, RTLD_NOW);
    assert(anchor);
    const heif_plugin_info *entry = NULL;
    OK(heif_load_plugin(file, &entry));
    assert(entry && entry->type == heif_plugin_type_encoder);
    OK(heif_unload_plugin(entry));
    char *dir = strdup(file);
    char *sep = strrchr(dir, '/');
    assert(sep);
    *sep = 0;
    const heif_plugin_info *entries[3] = {NULL, NULL, NULL};
    int count = 0;
    OK(heif_load_plugins(dir, entries, &count, 3));
    assert(count == 1 && entries[0] && !entries[1]);
    OK(heif_unload_plugin(entries[0]));
    assert(!dlclose(anchor));
    free(dir);
    printf("decoder-dav1d %d module %d\n", dav1d, count);
}

static void uncompressed(int explicit_size) {
    heif_context *c = heif_context_alloc();
    heif_image *img = NULL;
    OK(heif_image_create(16, 16, heif_colorspace_RGB, heif_chroma_444, &img));
    for (int i = 3; i < 6; ++i) {
        heif_channel ch = (heif_channel)i;
        OK(heif_image_add_plane(img, ch, 16, 16, 8));
        size_t stride;
        uint8_t *p = heif_image_get_plane2(img, ch, &stride);
        fill(p, stride, 16, 16, 1);
    }
    heif_unci_image_parameters *direct = heif_unci_image_parameters_alloc();
    direct->image_width = 32;
    direct->image_height = direct->tile_height = direct->tile_width = 16;
    heif_unci_image_parameters *nested = heif_unci_image_parameters_alloc();
    heif_unci_image_parameters_copy(nested, direct);
    nested->image_width = 16;
    heif_encoding_options *opts = heif_encoding_options_alloc();
    opts->unci_parameters = nested;
    heif_image_handle *h = NULL;
    RC("unci-missing", heif_context_add_empty_unci_image(c, NULL, NULL, img, &h));
    OK(heif_context_add_empty_unci_image(c, explicit_size ? direct : NULL, opts, img, &h));
    heif_encoding_options_free(opts);
    heif_unci_image_parameters_release(direct);
    heif_unci_image_parameters_release(nested);
    assert(heif_image_handle_get_width(h) == 16 + 16 * explicit_size);
    printf("unci %d x %d\n", heif_image_handle_get_width(h), heif_image_handle_get_height(h));
    heif_image_handle_release(h);
    heif_image_release(img);
    heif_context_free(c);
}

static void direct_grid(const char *path, int staged) {
    heif_context *c = heif_context_alloc();
    heif_encoder *e = NULL;
    OK(heif_context_get_encoder_for_format(c, heif_compression_AV1, &e));
    settings(e, 1);
    heif_image *tiles[] = {picture(), picture()};
    size_t stride = 0;
    uint8_t *p = heif_image_get_plane2(tiles[1], heif_channel_interleaved, &stride);
    for (int y = 0; y < 64; ++y) memset(p + y * stride, 71, 192);
    heif_image_handle *h = NULL;
    if (staged) {
        OK(heif_context_add_grid_image(c, 122, 64, 2, 1, NULL, &h));
        for (int i = 1; i >= 0; --i)
            OK(heif_context_add_image_tile(c, h, i, 0, tiles[i], e));
    } else {
        OK(heif_context_encode_grid(c, tiles, 2, 1, e, NULL, &h));
    }
    heif_image_release(tiles[0]);
    heif_image_release(tiles[1]);
    heif_image_handle_release(h);
    heif_encoder_release(e);
    OK(heif_context_write_to_file(c, path));
    heif_context_free(c);
    c = heif_context_alloc();
    OK(heif_context_read_from_file(c, path, NULL));
    OK(heif_context_get_primary_image_handle(c, &h));
    heif_image_tiling t;
    OK(heif_image_handle_get_image_tiling(h, 1, &t));
    assert(t.num_columns * t.num_rows == 2);
    printf("grid %u %u %u %u %u %u\n", t.num_columns, t.num_rows, t.tile_width, t.tile_height,
           t.image_width, t.image_height);
    for (uint32_t i = 0; i < 2; ++i) {
        heif_item_id id = 0;
        uint32_t x = i % t.num_columns, y = i / t.num_columns;
        OK(heif_image_handle_get_grid_image_tile_id(h, 1, x, y, &id));
        heif_image *img = NULL;
        OK(heif_image_handle_decode_image_tile(h, &img, heif_colorspace_RGB,
                                               heif_chroma_interleaved_RGB, NULL, x, y));
        const uint8_t *pixel = heif_image_get_plane_readonly2(img, heif_channel_interleaved, &stride);
        assert(id && pixel && stride >= 192);
        printf("tile %u %u %u %u\n", id, pixel[0], pixel[1], pixel[2]);
        heif_image_release(img);
    }
    heif_item_id invalid = 0;
    RC("outside", heif_image_handle_get_grid_image_tile_id(h, 0, t.num_columns, 0, &invalid));
    heif_image_handle_release(h);
    heif_context_free(c);
}

static heif_error receive(heif_context *c, const void *p, size_t n, void *opaque) {
    int *attempt = (int *)opaque;
    assert(c && p && n > 16 && !memcmp((const char *)p + 4, "ftyp", 4));
    heif_error result = {heif_error_Ok, heif_suberror_Unspecified, NULL};
    if ((*attempt)++ == 0) {
        result.code = heif_error_Encoding_error;
        result.message = "retry";
    }
    return result;
}

static void save_retry(const char *path) {
    heif_context *c = heif_context_alloc();
    heif_encoder *e = NULL;
    OK(heif_context_get_encoder_for_format(c, heif_compression_AV1, &e));
    settings(e, 1);
    heif_image *img = picture();
    heif_image_set_omaf_image_projection(img, heif_omaf_image_projection_equirectangular);
    assert(heif_image_get_omaf_image_projection(img) == heif_omaf_image_projection_equirectangular);
    heif_tai_timestamp_packet *src = heif_tai_timestamp_packet_alloc();
    src->tai_timestamp = 907;
    OK(heif_image_set_tai_timestamp(img, src));
    heif_tai_timestamp_packet_release(src);
    heif_image_handle *h = NULL;
    OK(heif_context_encode_image(c, img, e, NULL, &h));
    heif_image_release(img);
    heif_encoder_release(e);
    heif_image_handle_release(h);
    heif_context_set_write_mini_format(c, 1);
    heif_context_set_write_mini_format(c, 0);
    heif_writer writer = {1, receive};
    int attempt = 0;
    RC("writer-retry", heif_context_write(c, &writer, &attempt));
    OK(heif_context_write(c, &writer, &attempt));
    assert(attempt == 2);
    OK(heif_context_write_to_file(c, path));
    heif_context_free(c);
    c = heif_context_alloc();
    OK(heif_context_read_from_file(c, path, NULL));
    OK(heif_context_get_primary_image_handle(c, &h));
    heif_tai_timestamp_packet *v = NULL;
    OK(heif_item_get_property_tai_timestamp(c, heif_image_handle_get_item_id(h), &v));
    printf("retry projection %u time %llu\n", heif_image_handle_get_omaf_image_projection(h),
           v ? (unsigned long long)v->tai_timestamp : 0);
    if (v) heif_tai_timestamp_packet_release(v);
    heif_image_handle_release(h);
    heif_context_free(c);
}

static void store(const char *path) {
    heif_context *c = heif_context_alloc();
    heif_encoder *e = NULL;
    OK(heif_context_get_encoder_for_format(c, heif_compression_AV1, &e));
    settings(e, 1);
    heif_image *img = picture();
    heif_image_handle *h = NULL;
    OK(heif_context_encode_image(c, img, e, NULL, &h));
    heif_encoder_release(e);
    heif_item_id id = heif_image_handle_get_item_id(h);
    heif_image_handle_set_omaf_image_projection(h, heif_omaf_image_projection_cube_map);
    printf("projection %d\n", heif_image_handle_get_omaf_image_projection(h));
    heif_tai_timestamp_packet *src = heif_tai_timestamp_packet_alloc(), *copy = NULL;
    src->tai_timestamp = UINT64_C(0x987654321abcdef0);
    src->synchronization_state = src->timestamp_generation_failure = src->timestamp_is_modified = 1;
    for (int version = 0; version <= 2; version += 2) {
        src->version = (uint8_t)version;
        OK(heif_image_set_tai_timestamp(img, src));
        OK(heif_image_get_tai_timestamp(img, &copy));
        assert(copy);
        printf("stamp-v%d %u %llu\n", version, copy->version, (unsigned long long)copy->tai_timestamp);
        heif_tai_timestamp_packet_release(copy);
    }
    src->version = 1;
    OK(heif_image_set_tai_timestamp(img, src));
    OK(heif_image_get_tai_timestamp(img, &copy));
    assert(copy && copy != src && copy->tai_timestamp == src->tai_timestamp);
    heif_tai_timestamp_packet_release(copy);
    heif_image_release(img);
    heif_tai_clock_info *clock = heif_tai_clock_info_alloc();
    clock->time_uncertainty = UINT64_C(0xff11223344556677);
    clock->clock_resolution = 17;
    clock->clock_drift_rate = -451;
    clock->clock_type = 3;
    OK(heif_item_set_property_tai_clock_info(c, id, clock, NULL));
    OK(heif_item_set_property_tai_timestamp(c, id, src, NULL));
    RC("duplicate-clock", heif_item_set_property_tai_clock_info(c, id, clock, NULL));
    RC("duplicate-time", heif_item_set_property_tai_timestamp(c, id, src, NULL));
    heif_tai_timestamp_packet_release(src);
    heif_tai_clock_info_release(clock);

    OK(heif_context_add_exif_metadata(c, h, exif, sizeof exif));
    OK(heif_context_add_XMP_metadata(c, h, xmp, sizeof xmp - 1));
    OK(heif_context_add_XMP_metadata2(c, h, xmp, sizeof xmp - 1, heif_metadata_compression_auto));
    OK(heif_context_add_generic_metadata(c, h, blob, sizeof blob, "mime", "application/octet-stream"));
    heif_item_id uid = 0;
    OK(heif_context_add_generic_uri_metadata(c, h, blob, sizeof blob, uri, &uid));
    heif_text_item *text = NULL;
    OK(heif_image_handle_add_text_item(h, "text/plain", "你好！", &text));
    heif_property_id pid = 0;
    OK(heif_text_item_set_extended_language(text, "zh-Hans", &pid));
    printf("uri %u caption %u elng %u\n", uid, heif_text_item_get_id(text), pid);
    RC("duplicate-language", heif_text_item_set_extended_language(text, "en", NULL));
    heif_text_item_release(text);
    OK(heif_image_handle_add_text_item(h, "text/plain", "second", NULL));
    heif_image_handle_release(h);
    OK(heif_context_write_to_file(c, path));
    heif_context_free(c);
}

static void metadata(heif_image_handle *h) {
    heif_item_id ids[8] = {0};
    const char *filters[] = {NULL, "Exif", "mime", "uri ", "test"};
    for (int k = 0; k < 5; k++) {
        int n = heif_image_handle_get_number_of_metadata_blocks(h, filters[k]);
        int got = heif_image_handle_get_list_of_metadata_block_IDs(h, filters[k], ids, 1);
        assert(got == (n > 0));
        printf("metadata %d %d %u\n", k, n, got ? ids[0] : 0);
    }
    int n = heif_image_handle_get_list_of_metadata_block_IDs(h, NULL, ids, 8);
    assert(n == 5);
    for (int k = 0; k < n; k++) {
        const char *kind = heif_image_handle_get_metadata_type(h, ids[k]);
        const char *content = heif_image_handle_get_metadata_content_type(h, ids[k]);
        const char *item_uri = heif_image_handle_get_metadata_item_uri_type(h, ids[k]);
        size_t bytes = heif_image_handle_get_metadata_size(h, ids[k]);
        uint8_t data[128];
        assert(kind && content && item_uri && bytes > 0 && bytes < sizeof data);
        memset(data, 0xfc, sizeof data);
        OK(heif_image_handle_get_metadata(h, ids[k], data));
        assert(data[bytes] == 0xfc);
        printf("value %u [%s] [%s] [%s] ", ids[k], kind, content, item_uri);
        for (size_t j = 0; j < bytes; j++) printf("%02x", data[j]);
        puts("");
    }
    assert(!heif_image_handle_get_metadata_type(h, 999));
    RC("unknown-block", heif_image_handle_get_metadata(h, 999, NULL));
    RC("missing-buffer", heif_image_handle_get_metadata(h, ids[0], NULL));
}

static void detail(heif_context *c, heif_image_handle *h) {
    int count = heif_image_handle_get_number_of_text_items(h);
    heif_item_id ids[3] = {0};
    assert(count == 2);
    assert(heif_image_handle_get_list_of_text_item_ids(h, ids, 1) == 1 && !ids[1]);
    assert(heif_image_handle_get_list_of_text_item_ids(h, ids, 3) == 2 && !ids[2]);
    heif_text_item *text = NULL;
    RC("missing-text", heif_context_get_text_item(c, 999, &text));
    for (int j = 0; j < count; ++j) {
        OK(heif_context_get_text_item(c, ids[j], &text));
        assert(heif_text_item_get_id(text) == ids[j]);
        char *lang = NULL;
        RC("language", heif_text_item_get_property_extended_language(text, &lang));
        RC("read-language", heif_text_item_set_extended_language(text, "en-US", NULL));
        const char *caption = heif_text_item_get_content(text);
        assert(caption);
        heif_text_item_release(text);
        printf("caption %u [%s] [%s]\n", ids[j], caption, lang ? lang : "");
        heif_string_release(caption);
        if (lang) heif_string_release(lang);
    }
    heif_item_id id = heif_image_handle_get_item_id(h);
    heif_tai_clock_info *clock = NULL;
    heif_tai_timestamp_packet *time = NULL;
    OK(heif_item_get_property_tai_clock_info(c, id, &clock));
    OK(heif_item_get_property_tai_timestamp(c, id, &time));
    assert(clock && time);
    printf("clock %llu %u %d %u\n", (unsigned long long)clock->time_uncertainty,
           clock->clock_resolution, clock->clock_drift_rate, clock->clock_type);
    printf("time %llu %u %u %u\n", (unsigned long long)time->tai_timestamp, time->synchronization_state,
           time->timestamp_generation_failure, time->timestamp_is_modified);
    heif_tai_clock_info_release(clock);
    heif_tai_timestamp_packet_release(time);
    RC("unknown-time", heif_item_get_property_tai_timestamp(c, 999, &time));
    metadata(h);
}

static void pixels(heif_image_handle *h) {
    heif_image *img = NULL;
    OK(heif_decode_image(h, &img, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
    heif_tai_timestamp_packet *time = NULL;
    OK(heif_image_get_tai_timestamp(img, &time));
    printf("decoded %d %d %llu\n", heif_image_handle_get_omaf_image_projection(h),
           heif_image_get_omaf_image_projection(img), time ? (unsigned long long)time->tai_timestamp : 0);
    if (time) heif_tai_timestamp_packet_release(time);
    size_t stride = 0;
    const uint8_t *p = heif_image_get_plane_readonly2(img, heif_channel_interleaved, &stride);
    assert(p && stride >= 192 && heif_image_get_primary_width(img) == 64 && heif_image_get_primary_height(img) == 64);
    uint64_t hash = 0;
    for (int y = 0; y < 64; ++y)
        for (int x = 0; x < 192; ++x) hash = 257 * hash + p[y * stride + x];
    printf("rgb %016llx\n", (unsigned long long)hash);
    heif_image_release(img);
}

// Append a second copy of meta, replacing the original with a same-sized
// free box so that absolute offsets in iloc remain valid. Only generated
// fixtures with 32-bit box lengths are accepted here.
static uint32_t word(const uint8_t *p) {
    return (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | p[3];
}

static void groups(const uint8_t *data, size_t bytes) {
    const uint8_t group[] = {
        0, 0, 0, 64, 'g','r','p','l',
        0, 0, 0, 28, 'a','l','t','r', 0,0,0,0, 0,0,0,21, 0,0,0,2, 0,0,0,1, 0,0,0,2,
        0, 0, 0, 28, 's','l','i','d', 0,0,0,0, 0,0,0,22, 0,0,0,2, 0,0,0,3, 0,0,0,1
    };
    size_t start = word(data);
    assert(start + 8 <= bytes && !memcmp(data + start + 4, "meta", 4));
    uint32_t length = word(data + start);
    assert(length > 8 && length <= bytes - start);
    uint32_t with_group = length + sizeof group;
    uint8_t *copy = (uint8_t *)malloc(bytes + with_group);
    assert(copy);
    memcpy(copy, data, bytes);
    memcpy(copy + start + 4, "free", 4);
    memcpy(copy + bytes, data + start, length);
    for (int k = 0; k < 4; ++k) copy[bytes + k] = (uint8_t)(with_group >> (24 - k * 8));
    memcpy(copy + bytes + length, group, sizeof group);
    heif_context *c = heif_context_alloc();
    OK(heif_context_read_from_memory(c, copy, bytes + with_group, NULL));
    heif_context *budget = heif_context_alloc();
    heif_context_get_security_limits(budget)->max_size_entity_group = 1;
    RC("group-limit", heif_context_read_from_memory_without_copy(budget, copy, bytes + with_group, NULL));
    heif_context_free(budget);
    free(copy);
    const uint32_t types[] = {0, TAG("altr"), TAG("slid"), 0, TAG("altr")};
    const uint32_t items[] = {0, 1, 2, 3, 999};
    for (int k = 0; k < 5; ++k) {
        int count = -1;
        heif_entity_group *entries = heif_context_get_entity_groups(c, types[k], items[k], &count);
        printf("groups %d %d %d", k, count, !!entries);
        for (int j = 0; j < count; j++) {
            const heif_entity_group *g = entries + j;
            assert(g->num_entities == 2);
            printf(" %u/%08x/%u/%u", g->entity_group_id, g->entity_group_type,
                   g->entities[0], g->entities[1]);
        }
        puts("");
        heif_entity_groups_release(entries, count);
    }
    heif_context_free(c);
}

typedef struct {
    const uint8_t *bytes;
    size_t size, pos;
    int fail;
} Input;

static int64_t position(void *user) {
    return (int64_t)((Input *)user)->pos;
}

static int seek_to(int64_t pos, void *user) {
    Input *in = (Input *)user;
    if (pos < 0 || (uint64_t)pos > in->size) return 1;
    in->pos = (size_t)pos;
    return 0;
}

static int fetch(void *dst, size_t length, void *user) {
    Input *in = (Input *)user;
    if (in->fail || length > in->size - in->pos) return 1;
    memcpy(dst, in->bytes + in->pos, length);
    in->pos += length;
    return 0;
}

static heif_reader_grow_status wait_for(int64_t needed, void *user) {
    Input *in = (Input *)user;
    return (uint64_t)needed > in->size ? heif_reader_grow_status_size_beyond_eof :
                                        heif_reader_grow_status_size_reached;
}


static void inspect(const char *path) {
#ifdef __cplusplus
    heif::Context owner;
    owner.read_from_file(path);
    auto cover = owner.get_primary_image_handle();
    assert(cover.get_width() == 64 && cover.get_height() == 64);
#endif
    FILE *f = fopen(path, "rb");
    assert(f && fseek(f, 0, SEEK_END) == 0);
    long size = ftell(f);
    assert(size > 16 && size < 1024 * 1024);
    rewind(f);
    uint8_t *data = (uint8_t *)malloc((size_t)size);
    assert(data && fread(data, 1, (size_t)size, f) == (size_t)size);
    fclose(f);
    groups(data, (size_t)size);
    Input in = {data, (size_t)size, 0, 0};
    heif_reader reader;
    memset(&reader, 0, sizeof reader);
    reader.reader_api_version = 1;
    reader.get_position = position;
    reader.seek = seek_to;
    reader.read = fetch;
    reader.wait_for_file_size = wait_for;
    heif_context *c = heif_context_alloc();
    heif_image_handle *previous = NULL;
    for (int mode = 0; mode < 3; ++mode) {
        heif_context_set_max_decoding_threads(c, mode);
        if (!mode) {
            OK(heif_context_read_from_file(c, path, NULL));
        } else if (mode == 1) {
            OK(heif_context_read_from_memory_without_copy(c, data, (size_t)size, NULL));
        } else {
            OK(heif_context_read_from_reader(c, &reader, &in, NULL));
        }
        printf("source %d\n", mode);
        heif_image_handle *h = NULL;
        assert(heif_context_get_number_of_top_level_images(c) == 1);
        heif_item_id ids[2] = {0, 0};
        assert(heif_context_get_list_of_top_level_image_IDs(c, ids, 2) == 1 && !ids[1]);
        assert(heif_context_is_top_level_image_ID(c, ids[0]));
        assert(!heif_context_is_top_level_image_ID(c, 999));
        RC("unknown-image", heif_context_get_image_handle(c, 999, &h));
        assert(!h);
        OK(heif_context_get_image_handle(c, ids[0], &h));
        heif_image_handle_release(h);
        OK(heif_context_get_primary_image_handle(c, &h));
        assert(heif_image_handle_get_item_id(h) == ids[0]);
        FILE *dump = tmpfile();
        assert(dump);
        heif_context_debug_dump_boxes_to_file(c, fileno(dump));
        assert(ftell(dump) > 0);
        fclose(dump);
        detail(c, h);
        if (!mode) {
            RC("loaded-text", heif_image_handle_add_text_item(h, "text/plain", "third", NULL));
            RC("loaded-xmp", heif_context_add_XMP_metadata(c, h, xmp, sizeof xmp - 1));
        }

        if (previous) {
            pixels(previous);
            heif_image_handle_release(previous);
        }
        previous = h;
    }
    heif_context_free(c);
    in.fail = 1;
    heif_image *failed = NULL;
    RC("short-read", heif_decode_image(previous, &failed, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL));
    assert(!failed);
    in.fail = 0;
    pixels(previous);
    heif_image_handle_release(previous);
    free(data);
}

int main(int argc, char **argv) {
    assert(argc >= 4);
    setbuf(stdout, NULL);
    init(argv[1]);
    if (!strcmp(argv[2], "direct")) {
        assert(argc == 5);
        plugins(argv[4]);
        uncompressed(0);
        uncompressed(1);
        direct_grid(argv[3], 0);
        direct_grid(argv[3], 1);
        save_retry(argv[3]);
    } else if (!strcmp(argv[2], "write")) {
        store(argv[3]);
    } else {
        assert(!strcmp(argv[2], "read"));
        inspect(argv[3]);
    }
    heif_deinit();
    return 0;
}
