// SPDX-License-Identifier: LGPL-3.0-or-later
// Hold two revisions with the same numeric item ID through an unsuccessful
// read, a retry and destruction of their context. Retain both borrowed inputs.
#include "../author.h"
#include <inttypes.h>

typedef struct {
    const char *path;
    uint8_t data[65536];
    size_t used, pos;
} Input;

static void load(Input *s, const char *path) {
    FILE *f = fopen(path, "rb");
    assert(f);
    s->used = fread(s->data, 1, sizeof(s->data), f);
    assert(s->used && feof(f) && !fclose(f));
    s->path = path;
}
static int64_t tell(void *u) { return (int64_t)((Input *)u)->pos; }
static int seek_to(int64_t p, void *u) {
    Input *s = u;
    if ((uint64_t)p > s->used)
        return 1;
    s->pos = (size_t)p;
    return 0;
}
static int read_next(void *p, size_t n, void *u) {
    Input *s = u;
    if (n > s->used - s->pos)
        return 1;
    memcpy(p, s->data + s->pos, n);
    s->pos += n;
    return 0;
}
static heif_reader_grow_status wait_for(int64_t n, void *u) {
    return (uint64_t)n <= ((Input *)u)->used ? heif_reader_grow_status_size_reached
                                             : heif_reader_grow_status_size_beyond_eof;
}

static heif_image_handle *open_source(heif_context *c, Input *s, int mode) {
    static heif_reader r = {.reader_api_version = 1, .get_position = tell, .read = read_next,
                            .seek = seek_to, .wait_for_file_size = wait_for};
    s->pos = 0;
    if (mode == 0)
        OK(heif_context_read_from_file(c, s->path, NULL));
    else if (mode == 1) {
        uint8_t *copy = malloc(s->used);
        assert(copy);
        memcpy(copy, s->data, s->used);
        OK(heif_context_read_from_memory(c, copy, s->used, NULL));
        memset(copy, 0, s->used);
        free(copy);
    } else if (mode == 2)
        OK(heif_context_read_from_memory_without_copy(c, s->data, s->used, NULL));
    else
        OK(heif_context_read_from_reader(c, &r, s, NULL));
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(c, &h));
    assert(h && heif_image_handle_get_item_id(h) == 1);
    return h;
}

static uint64_t pixels(heif_image_handle *h) {
    heif_image *im = NULL;
    OK(heif_decode_image(h, &im, heif_colorspace_YCbCr, heif_chroma_420, NULL));
    uint64_t hash = UINT64_C(14695981039346656037);
    for (int k = 0; k < 3; k++) {
        size_t stride;
        const uint8_t *p = heif_image_get_plane_readonly2(im, (heif_channel)k, &stride);
        size_t w = k == 0 ? 64 : 32;
        assert(p && stride >= w && heif_image_get_width(im, (heif_channel)k) == (int)w &&
               heif_image_get_height(im, (heif_channel)k) == (int)w);
        for (size_t y = 0; y < w; y++)
            for (size_t x = 0; x < w; x++)
                hash = (hash ^ p[y * stride + x]) * UINT64_C(1099511628211);
    }
    heif_image_release(im);
    return hash;
}

int main(int argc, char **argv) {
    assert(argc == 6);
    init(argv[1]);
    Input first = {0}, next = {0}, last = {0};
    load(&first, argv[2]);
    load(&next, argv[3]);
    load(&last, argv[2]);
    heif_context *c = heif_context_alloc();
    heif_image_handle *a = open_source(c, &first, atoi(argv[4]));
    heif_image_handle *b = open_source(c, &next, atoi(argv[5]));
    uint64_t old = pixels(a), current = pixels(b);
    const uint8_t small[16] = {0};
    heif_error bad = heif_context_read_from_memory_without_copy(c, small, sizeof(small), NULL);
    assert(bad.code);
    heif_image_handle *d = open_source(c, &last, 1);
    heif_context_free(c);
    uint64_t third = pixels(d), second = pixels(b), initial = pixels(a);
    printf("%016" PRIx64 ",%016" PRIx64 ",%d/%d,%016" PRIx64 ",%016" PRIx64 ",%016" PRIx64 "\n",
           old, current, bad.code, bad.subcode, initial, second, third);
    heif_image_handle_release(d);
    heif_image_handle_release(b);
    heif_image_handle_release(a);
    heif_deinit();
    return 0;
}
