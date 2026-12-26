// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile once with libheif 1.23.7. No files, strings or metadata leave this client.
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <inttypes.h>
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <libheif/heif_properties.h>
#include <libheif/heif_tai_timestamps.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static int trace;
static uint64_t hash;
static void begin(void) { hash = UINT64_C(14695981039346656037); }
static void bytes(const void *p, size_t n) {
    const uint8_t *src = p;
    while (n--) hash = (hash ^ *src++) * UINT64_C(1099511628211);
}
static void number(uint64_t value) {
    uint8_t b[8];
    for (size_t i = 0; i < sizeof b; ++i) b[i] = (uint8_t)(value >> (8*i));
    bytes(b, sizeof b);
}
static void string(const char *s) {
    number(s ? strlen(s) : UINT64_MAX);
    if (s) bytes(s, strlen(s));
}
static int status(heif_error e) {
    number(e.code);
    number(e.subcode);
    return e.code;
}
static void checkpoint(const char *name, uint32_t id, uint32_t detail) {
    if (trace) fprintf(stderr, "%s %u %08x %016" PRIx64 "\n", name, id, detail, hash);
}
static void result(const char *name, int n) {
    printf("%s,%d,%016" PRIx64 "\n", name, n, hash);
}

static void item(heif_context *ctx, heif_item_id id) {
    number(id);
    number(heif_item_get_item_type(ctx, id));
    number(heif_item_is_item_hidden(ctx, id));
    string(heif_item_get_item_name(ctx, id));
    string(heif_item_get_mime_item_content_type(ctx, id));
    string(heif_item_get_mime_item_content_encoding(ctx, id));
    string(heif_item_get_uri_item_uri_type(ctx, id));
    checkpoint("item", id, heif_item_get_item_type(ctx, id));
    for (int i = 0; ; ++i) {
        uint32_t type = 0;
        heif_item_id *to = NULL;
        size_t count = heif_context_get_item_references(ctx, id, i, &type, &to);
        number(count);
        number(type);
        for (size_t j = 0; j < count; ++j) number(to[j]);
        heif_release_item_references(ctx, &to);
        assert(!to);
        if (!count) break;
    }
    checkpoint("references", id, 0);
    heif_metadata_compression compression = heif_metadata_compression_unknown;
    uint8_t *raw = NULL;
    size_t size = 0;
    if (!status(heif_item_get_item_data(ctx, id, &compression, &raw, &size))) {
        number(compression);
        number(size);
        bytes(raw, size);
    }
    heif_release_item_data(ctx, &raw);
    assert(!raw);
    checkpoint("item-data", id, compression);
}

static void annotations(heif_context *ctx, heif_item_id id) {
    char *language = NULL;
    if (!status(heif_item_get_property_extended_language(ctx, id, &language))) {
        string(language);
        heif_string_release(language);
    }
    heif_tai_clock_info *clock = NULL;
    status(heif_item_get_property_tai_clock_info(ctx, id, &clock));
    number(clock != NULL);
    if (clock) {
        number(clock->version);
        number(clock->time_uncertainty);
        number(clock->clock_resolution);
        number(clock->clock_drift_rate);
        number(clock->clock_type);
        heif_tai_clock_info_release(clock);
    }
    heif_tai_timestamp_packet *packet = NULL;
    status(heif_item_get_property_tai_timestamp(ctx, id, &packet));
    number(packet != NULL);
    if (packet) {
        number(packet->version);
        number(packet->tai_timestamp);
        number(packet->synchronization_state);
        number(packet->timestamp_generation_failure);
        number(packet->timestamp_is_modified);
        heif_tai_timestamp_packet_release(packet);
    }
    checkpoint("annotations", id, 0);
}

static void property(heif_context *ctx, heif_item_id id, heif_property_id prop, int w, int h) {
    heif_item_property_type type = heif_item_get_property_type(ctx, id, prop);
    number(prop);
    number(type);
    number(heif_item_get_properties_of_type(ctx, id, type, NULL, 0));
    if (type == heif_item_property_type_transform_rotation)
        number(heif_item_get_property_transform_rotation_ccw(ctx, id, prop));
    if (type == heif_item_property_type_transform_mirror)
        number(heif_item_get_property_transform_mirror(ctx, id, prop));
    if (type == heif_item_property_type_transform_crop) {
        int l = 0, t = 0, r = 0, b = 0;
        heif_item_get_property_transform_crop_borders(ctx, id, prop, w, h, &l, &t, &r, &b);
        number(l); number(t); number(r); number(b);
    }
    if (type == heif_item_property_type_user_description) {
        heif_property_user_description *desc = NULL;
        if (!status(heif_item_get_property_user_description(ctx, id, prop, &desc))) {
            number(desc->version);
            string(desc->lang);
            string(desc->name);
            string(desc->description);
            string(desc->tags);
            heif_property_user_description_release(desc);
        }
    }
    checkpoint("property", id, type);
    size_t n = 0;
    if (!status(heif_item_get_property_raw_size(ctx, id, prop, &n))) {
        uint8_t *buf = malloc(n ? n : 1);
        assert(buf);
        number(n);
        if (!status(heif_item_get_property_raw_data(ctx, id, prop, buf))) bytes(buf, n);
        free(buf);
        if (type == heif_item_property_type_uuid) {
            uint8_t uuid[16] = {0};
            if (!status(heif_item_get_property_uuid_type(ctx, id, prop, uuid))) bytes(uuid, sizeof uuid);
        }
    }
    checkpoint("raw", id, type);
}

static int properties(heif_context *ctx, heif_item_id id, int w, int h) {
    number(id);
    heif_property_id ids[256];
    heif_item_property_type all = heif_item_property_type_invalid;
    int n = heif_item_get_properties_of_type(ctx, id, all, NULL, 0);
    assert(0 <= n && n <= 255);
    number(n);
    assert(heif_item_get_properties_of_type(ctx, id, all, ids, 1) == (n != 0));
    assert(heif_item_get_properties_of_type(ctx, id, all, ids, n) == n);
    for (int i = 0; i < n; i++) property(ctx, id, ids[i], w, h);
    int transforms = heif_item_get_transformation_properties(ctx, id, NULL, 0);
    assert(0 <= transforms && transforms <= n);
    assert(heif_item_get_transformation_properties(ctx, id, ids, transforms) == transforms);
    number(transforms);
    for (int i = 0; i < transforms; ++i) number(ids[i]);
    number(heif_item_get_property_type(ctx, id, 0));
    number(heif_item_get_property_type(ctx, id, n + 1));
    annotations(ctx, id);
    return n;
}

static int metadata(const heif_image_handle *image) {
    const char *filters[] = { "Exif", "mime", "uri ", "unknown" };
    for (size_t j = 0; j < sizeof filters / sizeof *filters; ++j) {
        heif_item_id id = 0;
        number(heif_image_handle_get_number_of_metadata_blocks(image, filters[j]));
        number(heif_image_handle_get_list_of_metadata_block_IDs(image, filters[j], &id, 1));
        number(id);
    }
    int n = heif_image_handle_get_number_of_metadata_blocks(image, NULL);
    assert(0 <= n && n <= 1000000);
    heif_item_id *ids = calloc(n ? n : 1, sizeof *ids);
    assert(ids && heif_image_handle_get_list_of_metadata_block_IDs(image, NULL, ids, n) == n);
    number(n);
    for (int j = 0; j < n; ++j) {
        heif_item_id id = ids[j];
        number(id);
        string(heif_image_handle_get_metadata_type(image, id));
        string(heif_image_handle_get_metadata_content_type(image, id));
        string(heif_image_handle_get_metadata_item_uri_type(image, id));
        size_t size = heif_image_handle_get_metadata_size(image, id);
        number(size);
        uint8_t *buf = malloc(size ? size : 1);
        assert(buf);
        if (!status(heif_image_handle_get_metadata(image, id, buf))) bytes(buf, size);
        free(buf);
        checkpoint("metadata", id, (uint32_t)size);
    }
    free(ids);
    return n;
}

static void contract(heif_context *ctx) {
    heif_tai_clock_info *clock = heif_tai_clock_info_alloc();
    heif_tai_clock_info *clock2 = heif_tai_clock_info_alloc();
    assert(clock && clock2 && clock->version == 1 && clock->time_uncertainty == UINT64_MAX);
    assert(!clock->clock_resolution && clock->clock_drift_rate == INT32_MAX && !clock->clock_type);
    clock->clock_type = 1;
    heif_tai_clock_info_copy(clock2, clock);
    assert(clock2->clock_type == 1);
    heif_tai_clock_info_release(clock);
    heif_tai_clock_info_release(clock2);
    heif_tai_timestamp_packet *packet = heif_tai_timestamp_packet_alloc();
    heif_tai_timestamp_packet *packet2 = heif_tai_timestamp_packet_alloc();
    assert(packet && packet2 && packet->version == 1 && !packet->tai_timestamp);
    packet->tai_timestamp = UINT64_MAX;
    heif_tai_timestamp_packet_copy(packet2, packet);
    assert(packet2->tai_timestamp == UINT64_MAX);
    heif_tai_timestamp_packet_release(packet);
    heif_tai_timestamp_packet_release(packet2);
    assert(!heif_context_get_list_of_item_IDs(ctx, NULL, 5));
    assert(!heif_context_get_item_references(ctx, 0, -1, NULL, NULL));
    uint8_t *raw = NULL;
    assert(heif_item_get_item_data(ctx, 0, NULL, &raw, NULL).subcode == heif_suberror_Null_pointer_argument);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    trace = getenv("HEIF_METADATA_TRACE") != NULL;
    Dl_info info;
    struct stat a, b;
    assert(dladdr((void *)heif_context_get_number_of_items, &info) && info.dli_fname);
    assert(!stat(info.dli_fname, &a) && !stat(argv[1], &b));
    assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
    assert(!heif_init(NULL).code);
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_error err = heif_context_read_from_file(ctx, argv[2], NULL);
    if (err.code) {
        begin(); status(err);
        result("items", -1); result("properties", -1); result("metadata", -1);
    } else {
        contract(ctx);
        int n = heif_context_get_number_of_items(ctx);
        assert(n >= 0 && n <= 1000);
        heif_item_id ids[1000];
        assert(heif_context_get_list_of_item_IDs(ctx, ids, 1) == (n != 0));
        assert(heif_context_get_list_of_item_IDs(ctx, ids, n) == n);
        begin();
        for (int method = 0; method <= 5; ++method) number(heif_metadata_compression_method_supported(method));
        for (int i = 0; i < n; ++i) item(ctx, ids[i]);
        result("items", n);
        heif_image_handle *image = NULL;
        err = heif_context_get_primary_image_handle(ctx, &image);
        int w = image ? heif_image_handle_get_ispe_width(image) : 0;
        int h = image ? heif_image_handle_get_ispe_height(image) : 0;
        int total = 0;
        begin();
        for (int i = 0; i < n; ++i) total += properties(ctx, ids[i], w, h);
        result("properties", total);
        heif_context_free(ctx);
        ctx = NULL;
        begin();
        if (status(err)) result("metadata", -1);
        else result("metadata", metadata(image));
        if (image) heif_image_handle_release(image);
    }
    if (ctx) heif_context_free(ctx);
    heif_deinit();
    return 0;
}
