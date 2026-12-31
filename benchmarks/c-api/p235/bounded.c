// SPDX-License-Identifier: LGPL-3.0-or-later
// Observe which access units reach the application reader on each call.
#include "../author.h"
#include <libheif/heif_sequences.h>
enum { N = 96 };
typedef struct {
    size_t pos, n;
} range;
typedef struct {
    FILE *f;
    size_t len;
    range packet[2][N];
    unsigned read, max_read, partial, first_read, unique;
    unsigned visits[2][N];
} source;

static int64_t pos(void *p) { return ftell(((source *)p)->f); }
static int seek(int64_t mark, void *p) { return fseek(((source *)p)->f, mark, SEEK_SET) != 0; }
static heif_reader_grow_status wait_size(int64_t mark, void *p) {
    return mark >= 0 && (uint64_t)mark <= ((source *)p)->len ? heif_reader_grow_status_size_reached
                                                             : heif_reader_grow_status_size_beyond_eof;
}
static heif_reader_range_request_result request(uint64_t at, uint64_t end, void *p) {
    source *s = p;
    assert(at <= end);
    return (heif_reader_range_request_result){.status = wait_size((int64_t)end, s),
                                              .range_end = end < s->len ? end : s->len};
}
static int obtain(void *buf, size_t n, void *ptr) {
    source *s = ptr;
    size_t at = (size_t)pos(s);
    if (n > s->len || at > s->len - n)
        return 1;
    for (int j = 0; j < 2; j++)
        for (int i = 0; i < N; i++) {
            range r = s->packet[j][i];
            if (r.pos + r.n <= at || r.pos >= at + n)
                continue;
            if (at != r.pos || n != r.n) {
                s->partial++;
                continue;
            }
            s->read++;
            if (!s->visits[j][i]++)
                s->unique++;
        }
    return fread(buf, 1, n, s->f) != n;
}
static int verify(heif_image *im, unsigned i) {
    for (unsigned c = 0; c < 4; c++) {
        size_t stride = 0;
        heif_channel ch = c == 3 ? heif_channel_Alpha : (heif_channel)c;
        const uint8_t *b = heif_image_get_plane_readonly2(im, ch, &stride);
        unsigned n = c == 1 || c == 2 ? 32 : 64;
        if (!b || stride < n || heif_image_get_width(im, ch) != (int)n ||
            heif_image_get_height(im, ch) != (int)n)
            return 0;
        for (unsigned k = 0; k < n * n; k++) {
            uint32_t v = (i * 4 * 4096 + c * 4096 + k + 1) * UINT32_C(0x9e3779b9);
            v ^= v >> 13;
            if (b[k / n * stride + k % n] != (v * UINT32_C(0xf1357ae5) >> 24))
                return 0;
        }
    }
    return heif_image_get_duration(im) == 24 + i % 5;
}
int main(int argc, char **argv) {
    assert(argc == 6);
    init(argv[1]);
    int version = atoi(argv[3]), aliases = atoi(argv[4]);
    unsigned cap = atoi(argv[5]);
    source s = {.f = fopen(argv[2], "rb")};
    assert(s.f && !fseek(s.f, 0, SEEK_END));
    s.len = (size_t)pos(&s);
    rewind(s.f);
    char path[96];
    assert(snprintf(path, sizeof(path), "%s.layout", argv[2]) > 0);
    FILE *list = fopen(path, "r");
    assert(list);
    for (int j = 0; j < 2; j++)
        for (int i = 0; i < N; i++) {
            range *p = &s.packet[j][i];
            assert(fscanf(list, "%zu%zu", &p->pos, &p->n) == 2 && p->pos + p->n <= s.len);
        }
    fclose(list);
    heif_reader r = {.reader_api_version = version,
                     .get_position = pos,
                     .seek = seek,
                     .read = obtain,
                     .wait_for_file_size = wait_size,
                     .request_range = version == 2 ? request : NULL};
    heif_context *ctx = heif_context_alloc();
    heif_context_get_security_limits(ctx)->max_total_memory = cap;
    heif_error rc = heif_context_read_from_reader(ctx, &r, &s, NULL);
    unsigned prefetch = s.read, count = 0, exact = 0, groups = 0;
    if (!rc.code) {
        heif_track *a = heif_context_get_track(ctx, 0),
                   *b = aliases ? heif_context_get_track(ctx, 0) : NULL;
        assert(a && (!aliases || b));
        for (; count < 2 * N + 1; count++) {
            unsigned before = s.read;
            heif_image *frame = NULL;
            rc = heif_track_decode_next_image(b && (count & 1) ? b : a, &frame, heif_colorspace_undefined,
                                              heif_chroma_undefined, NULL);
            if (rc.code)
                break;
            assert(frame);
            exact += verify(frame, count % N);
            unsigned used = s.read - before;
            if (!count)
                s.first_read = used;
            if (used > s.max_read)
                s.max_read = used;
            groups += used != 0;
            heif_image_release(frame);
        }
        heif_track_release(a);
        if (b)
            heif_track_release(b);
    }
    heif_context_free(ctx);
    fclose(s.f);
    heif_deinit();
    printf("%d/%d,%u,%u,%u,%u,%u,%u,%u,%u,%u\n", rc.code, rc.subcode, count, exact, prefetch, s.read,
           s.partial, s.unique, s.first_read, s.max_read, groups);
    return 0;
}
