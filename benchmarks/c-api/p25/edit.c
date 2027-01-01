// SPDX-License-Identifier: LGPL-3.0-or-later
// One binary linked against the original ABI. The optional removal symbol
// must be absent from both providers when using the stock contract.
#include "../author.h"
#ifdef HEIF_RS_EDIT_INSTALLED
#include <libheif/heif_rs_edit.h>
#endif

typedef heif_error (*detach_fn)(heif_context*, const heif_image_handle*, heif_item_id);
static const char marker[] =
    "<x:xmpmeta xmlns:x='adobe:ns:meta/' x:xmptk='libheif-rs P25 重写'/>";

struct sink {
    heif_context *owner;
    unsigned calls;
    FILE *compare;
};

static heif_error collect(heif_context *ctx, const void *data, size_t n, void *user) {
    struct sink *s = user;
    assert(s->owner == ctx && data && n);
    s->calls++;
    heif_item_id id;
    OK(heif_context_get_primary_image_ID(ctx, &id));
    if (!s->compare)
        return (heif_error){heif_error_Encoding_error, heif_suberror_Cannot_write_output_data,
                            "short write"};
    const unsigned char *p = data;
    while (n) {
        unsigned char buf[8192];
        size_t len = n > sizeof(buf) ? sizeof(buf) : n;
        assert(fread(buf, 1, len, s->compare) == len && !memcmp(buf, p, len));
        p += len;
        n -= len;
    }
    return (heif_error){heif_error_Ok, heif_suberror_Unspecified, NULL};
}

static void save(heif_context *ctx, const char *path, int editable) {
    heif_writer writer = {1, collect};
    struct sink s = {ctx, 0, NULL};
    heif_error e = heif_context_write(ctx, &writer, &s);
    if (!editable) {
        assert(e.code == 4 && !e.subcode && !s.calls);
        e = heif_context_write(ctx, &writer, &s);
        assert(e.code == 4 && !e.subcode && !s.calls);
        return;
    }
    assert(e.code == 9 && e.subcode == 5000 && s.calls == 1);
    OK(heif_context_write_to_file(ctx, path));
    s.compare = fopen(path, "rb");
    assert(s.compare);
    OK(heif_context_write(ctx, &writer, &s));
    assert(s.calls == 2 && fgetc(s.compare) == EOF && feof(s.compare) && !fclose(s.compare));
}

static heif_image_handle *get(heif_context *ctx, heif_item_id id) {
    heif_image_handle *h = NULL;
    OK(heif_context_get_image_handle(ctx, id, &h));
    assert(h);
    return h;
}

static int count(const heif_image_handle *h) {
    return heif_image_handle_get_number_of_metadata_blocks(h, NULL);
}

// Never fetch or uncompress unrelated input attachments.
static heif_item_id added(const heif_image_handle *h, heif_item_id id) {
    int n = count(h);
    assert(n > 0);
    heif_item_id *ids = calloc(n, sizeof(*ids));
    assert(ids && heif_image_handle_get_list_of_metadata_block_IDs(h, NULL, ids, n) == n);
    if (!id) {
        for (int i = 0; i < n; ++i)
            if (ids[i] > id)
                id = ids[i];
    }
    int matches = 0;
    for (int i = 0; i < n; ++i)
        matches += ids[i] == id;
    free(ids);
    assert(matches == 1);
    assert(!strcmp(heif_image_handle_get_metadata_type(h, id), "mime"));
    assert(!strcmp(heif_image_handle_get_metadata_content_type(h, id), "application/rdf+xml"));
    assert(heif_image_handle_get_metadata_size(h, id) == sizeof(marker) - 1);
    char data[sizeof(marker)];
    OK(heif_image_handle_get_metadata(h, id, data));
    assert(!memcmp(data, marker, sizeof(marker) - 1));
    return id;
}

static void emit(heif_error e) { printf("%d/%d", e.code, e.subcode); }

int main(int argc, char **argv) {
    assert(argc == 3 || argc == 5);
    init(argv[1]);
#ifdef HEIF_RS_EDIT_INSTALLED
    detach_fn detach = heif_rs_context_remove_metadata;
#else
    detach_fn detach = (detach_fn)dlsym(RTLD_DEFAULT, "heif_rs_context_remove_metadata");
#endif
    assert((detach != NULL) == !strcmp(argv[2], "edit"));
    if (detach)
        check_provider((const void *)detach, argv[1]);

    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_error read = heif_context_read_from_file(ctx, argc == 5 ? argv[3] : "source.bin", NULL);
    emit(read);
    if (!read.code) {
        heif_item_id primary;
        OK(heif_context_get_primary_image_ID(ctx, &primary));
        if (argc == 5) {
            heif_image_handle *selected = get(ctx, primary);
            printf(" %u %u", primary, added(selected, (heif_item_id)strtoul(argv[4], NULL, 10)));
            heif_image_handle_release(selected);
        } else {
            int n = heif_context_get_number_of_top_level_images(ctx);
            assert(n > 0);
            heif_item_id *ids = calloc(n, sizeof(*ids));
            assert(ids && heif_context_get_list_of_top_level_image_IDs(ctx, ids, n) == n);
            heif_item_id target = primary;
            for (int i = 0; i < n; i++)
                if (ids[i] != primary && (target == primary || ids[i] < target))
                    target = ids[i];
            free(ids);
            heif_image_handle *before = get(ctx, target);
            int initial = count(before);
            OK(heif_context_set_primary_image(ctx, before));
            heif_item_id check = 0;
            OK(heif_context_get_primary_image_ID(ctx, &check));
            assert(check == target);
            heif_error e = heif_context_add_XMP_metadata2(ctx, before, marker, sizeof(marker) - 1,
                                                         heif_metadata_compression_off);
            printf(" %u %u %d ", primary, target, n);
            emit(e);
            if (detach) {
                OK(e);
                heif_image_handle *current = get(ctx, target);
                assert(count(before) == initial && count(current) == initial + 1);
                heif_item_id id = added(current, 0);
                assert(detach(ctx, before, id).code && detach(ctx, current, target).code);
                heif_context *foreign = heif_context_alloc();
                OK(heif_context_read_from_file(foreign, "source.bin", NULL));
                heif_image_handle *other = get(foreign, target);
                assert(detach(ctx, other, id).code);
                assert(heif_context_set_primary_image(ctx, other).code);
                heif_image_handle_release(other);
                heif_context_free(foreign);
                save(ctx, "added.bin", 1);
                OK(detach(ctx, current, id));
                assert(added(current, id) == id); // immutable prior snapshot
                heif_image_handle *restored = get(ctx, target);
                assert(count(restored) == initial && detach(ctx, restored, id).code);
                heif_image_handle *original = get(ctx, primary);
                OK(heif_context_set_primary_image(ctx, original));
                save(ctx, "restored.bin", 1);
                // Reuse the numeric ID. A stale handle must not remove the new item.
                OK(heif_context_add_XMP_metadata(ctx, restored, marker, sizeof(marker) - 1));
                heif_image_handle *latest = get(ctx, target);
                assert(added(latest, id) == id && detach(ctx, current, id).code);
                OK(detach(ctx, latest, id));
                save(ctx, "again.bin", 1);
                printf(" %u", id);
                heif_image_handle_release(latest);
                heif_image_handle_release(original);
                heif_image_handle_release(restored);
                heif_image_handle_release(current);
            } else {
                save(ctx, NULL, 0);
            }
            heif_image_handle_release(before);
        }
    }
    puts("");
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
