// SPDX-License-Identifier: LGPL-3.0-or-later
// Two-image example.heic from the pinned libheif distribution.
#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <libheif/heif.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

typedef enum {
    OK, TINY, PREFIX, TIMEOUT, END, BAD_REQUEST, BAD_INITIAL, SHORT_READ,
    SEEK_ERROR, EXTRA, STATIC_MSG, META_ONLY, SECOND, RETRY, REOPEN, REPEAT, SLOW_PREFIX
} fault;

typedef struct {
    uint8_t *data;
    size_t size, pos, end, start;
    fault mode;
    int requested, payload, waits, payload_reads, payload_requests;
} source;

static int releases;
static const char message[] = "test stream error";
static void release_message(const char *text) {
    assert(text == message);
    ++releases;
}

static int64_t position(void *u) {
    source *s = u;
    return (int64_t)s->pos;
}

static int seek(int64_t offset, void *u) {
    source *s = u;
    if (offset < 0 || (uint64_t)offset > s->size ||
        (s->payload && s->mode == SEEK_ERROR)) return 1;
    s->pos = (size_t)offset;
    return 0;
}

static int read_bytes(void *p, size_t size, void *u) {
    source *s = u;
    assert(p && size && s->pos <= s->size && size <= s->size - s->pos);
    if (s->payload && s->mode == SHORT_READ) return 1;
    for (size_t i = s->start; i < s->size && i < s->pos + size; ) {
        uint8_t *box = s->data + i;
        uint32_t n = ((uint32_t)box[0] << 24) | (box[1] << 16) | (box[2] << 8) | box[3];
        assert(n >= 8 && n <= s->size - i);
        if (s->pos < i + n && s->pos + size > i + 8) {
            assert(s->payload); // no compressed bytes in the metadata phase
            s->payload_reads++;
        }
        i += n;
    }
    memcpy(p, s->data + s->pos, size);
    s->pos += size;
    return 0;
}

static heif_reader_grow_status wait_size(int64_t target, void *u) {
    source *s = u;
    assert(target >= 0);
    ++s->waits;
    if (!s->payload && s->mode == SLOW_PREFIX && (uint64_t)target > s->end)
        return heif_reader_grow_status_timeout;
    if (s->payload && s->mode == TIMEOUT) return heif_reader_grow_status_timeout;
    if (s->payload && s->mode == END) return heif_reader_grow_status_size_beyond_eof;
    return ((uint64_t)target <= s->end) ? heif_reader_grow_status_size_reached :
                                        heif_reader_grow_status_size_beyond_eof;
}

static heif_reader_range_request_result request(uint64_t start, uint64_t end, void *u) {
    source *s = u;
    assert(start < end);
    ++s->requested;
    if (s->payload) ++s->payload_requests;
    heif_reader_range_request_result r = {0};
    if ((s->payload && (s->mode == BAD_REQUEST || s->mode == STATIC_MSG)) ||
        (!s->payload && s->mode == BAD_INITIAL)) {
        r.status = heif_reader_grow_status_error;
        r.reader_error_code = 42;
        r.reader_error_msg = message;
    } else if (end > s->end) {
        r.status = heif_reader_grow_status_size_beyond_eof;
        r.range_end = s->end;
    } else {
        r.status = heif_reader_grow_status_size_reached;
        r.range_end = s->mode == EXTRA ? s->end : end;
    }
    return r;
}

static void scenario(source s, int v, fault mode, const char *name) {
    releases = 0;
    s.mode = mode;
    if (mode == TINY) s.end = 17;
    if (mode == PREFIX) s.end = 1024;
    if (mode == META_ONLY || mode == SLOW_PREFIX) s.end = s.start;
    heif_reader reader = {
        .reader_api_version = v,
        .get_position = position, .read = read_bytes, .seek = seek,
        .wait_for_file_size = wait_size, .request_range = request,
        .release_error_msg = mode == STATIC_MSG ? NULL : release_message
    };
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_error err = heif_context_read_from_reader(ctx, &reader, &s, NULL);
    if (!err.code && mode == REOPEN) {
        s.pos = 0;
        err = heif_context_read_from_reader(ctx, &reader, &s, NULL);
    }
    const char *stage = "read";
    int width = 0, height = 0;
    uint64_t hash = 0;
    heif_image_handle *h = NULL;
    if (!err.code) {
        stage = "handle";
        if (mode == SECOND) {
            heif_item_id ids[2], primary;
            assert(heif_context_get_list_of_top_level_image_IDs(ctx, ids, 2) == 2);
            assert(!heif_context_get_primary_image_ID(ctx, &primary).code);
            err = heif_context_get_image_handle(ctx, ids[ids[0] == primary], &h);
        } else {
            err = heif_context_get_primary_image_handle(ctx, &h);
        }
        if (!err.code) {
            width = heif_image_handle_get_width(h);
            height = heif_image_handle_get_height(h);
        }
    }
    heif_context_free(ctx);
    if (h) {
        stage = "decode";
        s.payload = 1;
        s.end = s.size;
        heif_image *image = NULL;
        if (mode == RETRY || mode == REPEAT) {
            if (mode == RETRY) s.mode = TIMEOUT;
            err = heif_decode_image(h, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL);
            if (mode == RETRY) {
                assert(err.code == heif_error_Invalid_input && err.subcode == heif_suberror_End_of_data);
                s.mode = OK;
            } else {
                assert(!err.code && image);
                heif_image_release(image);
            }
            image = NULL;
        }
        err = heif_decode_image(h, &image, heif_colorspace_RGB, heif_chroma_interleaved_RGB, NULL);
        if (!err.code) {
            assert(image && s.payload_reads && width > 0 && height > 0);
            stage = "ok";
            int stride = 0;
            const uint8_t *pixels = heif_image_get_plane_readonly(image, heif_channel_interleaved, &stride);
            assert(pixels && stride >= 3*width);
            hash = UINT64_C(14695981039346656037);
            for (int y = 0; y < height; ++y)
                for (int x = 0; x < 3*width; ++x)
                    hash = (hash ^ pixels[(size_t)y*stride+x]) * UINT64_C(1099511628211);
            heif_image_release(image);
        }
        heif_image_handle_release(h);
    }
    assert(v != 1 || s.requested == 0);
    assert(v != 2 || s.requested > 0);
    if (getenv("TRACE"))
        fprintf(stderr, "%d %s waits=%d ranges=%d reads=%d requests=%d\n", v, name,
                s.waits, s.requested, s.payload_reads, s.payload_requests);
    printf("%d,%s,%s,%d,%d,%d,%d,%016llx,%d,%d\n", v, name, stage, err.code, err.subcode,
           width, height, (unsigned long long)hash, s.payload_requests > 0, releases);
}

int main(int argc, char **argv) {
    assert(argc == 2);
    Dl_info info;
    struct stat a, b;
    const char *provider = getenv("HEIF_READER_PROVIDER");
    assert(provider && dladdr((void*)heif_context_read_from_reader, &info) && info.dli_fname &&
           !stat(provider, &a) && !stat(info.dli_fname, &b) &&
           a.st_dev == b.st_dev && a.st_ino == b.st_ino);
    assert(!heif_init(NULL).code);
    FILE *f = fopen(argv[1], "rb");
    assert(f && !fseek(f, 0, SEEK_END));
    long n = ftell(f);
    assert(n == 718114 && !fseek(f, 0, SEEK_SET));
    source s = { .size = (size_t)n, .end = (size_t)n, .start = 949, .data = malloc((size_t)n) };
    assert(s.data && fread(s.data, 1, s.size, f) == s.size && !fclose(f));
    assert(!memcmp(s.data + s.start + 4, "mdat", 4));
    for (int v = 1; v <= 2; ++v) {
        scenario(s, v, OK, "normal");
        scenario(s, v, TINY, "too_small");
        scenario(s, v, PREFIX, "growing");
        scenario(s, v, META_ONLY, "header_only");
        if (v == 1) scenario(s, v, SLOW_PREFIX, "header_timeout");
        scenario(s, v, SECOND, "second");
        scenario(s, v, RETRY, "retry");
        scenario(s, v, REPEAT, "repeat");
        scenario(s, v, REOPEN, "reopen");
        scenario(s, v, TIMEOUT, "timeout");
        scenario(s, v, END, "eof");
        scenario(s, v, SHORT_READ, "short_read");
        scenario(s, v, SEEK_ERROR, "failed_seek");
    }
    scenario(s, 2, BAD_REQUEST, "range_error");
    scenario(s, 2, STATIC_MSG, "static_error");
    scenario(s, 2, BAD_INITIAL, "initial_error");
    scenario(s, 2, EXTRA, "overfetch");
    free(s.data);
    heif_deinit();
}
