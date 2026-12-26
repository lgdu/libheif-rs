// SPDX-License-Identifier: LGPL-3.0-or-later
// Use the same lifetime checks, image metadata and row hashes as client.c.
// The reader and its state outlive the context and the last decoding handle.
#define _GNU_SOURCE
#include <libheif/heif.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <assert.h>
#include <stdint.h>

struct source {
    const unsigned char *bytes;
    size_t len;
    size_t pos;
    size_t reads;
    size_t bytes_read;
    size_t at_metadata;
    size_t ranges;
};
static struct source input;
static heif_reader reader;
static int count;
static heif_error warnings[256];

static int64_t tell_callback(void *p) {
    return (int64_t)((struct source *)p)->pos;
}

static int read_callback(void *out, size_t len, void *p) {
    struct source *src = p;
    if (len > src->len - src->pos) return 1;
    memcpy(out, src->bytes + src->pos, len);
    src->pos += len;
    src->reads++;
    src->bytes_read += len;
    return 0;
}

static int seek_callback(int64_t pos, void *p) {
    struct source *src = p;
    if (pos < 0 || (uint64_t)pos > src->len) return 1;
    src->pos = (size_t)pos;
    return 0;
}

static heif_reader_grow_status wait_callback(int64_t size, void *p) {
    struct source *src = p;
    return size >= 0 && (uint64_t)size <= src->len ? heif_reader_grow_status_size_reached
                                                   : heif_reader_grow_status_size_beyond_eof;
}

static heif_reader_range_request_result request_callback(uint64_t start, uint64_t end, void *p) {
    struct source *src = p;
    assert(start <= end);
    src->ranges++;
    return (heif_reader_range_request_result){
        .status = end <= src->len ? heif_reader_grow_status_size_reached
                                  : heif_reader_grow_status_size_beyond_eof,
        .range_end = end <= src->len ? end : src->len
    };
}

static heif_error stream_read(heif_context *ctx, const void *bytes, size_t len,
                              const heif_reading_options *opts) {
    input.bytes = bytes;
    input.len = len;
    heif_error e = heif_context_read_from_reader(ctx, &reader, &input, opts);
    input.at_metadata = input.bytes_read;
    return e;
}

static heif_error stream_decode(const heif_image_handle *h, heif_image **img,
                                heif_colorspace cs, heif_chroma chroma,
                                const heif_decoding_options *options) {
    heif_error e = heif_decode_image(h, img, cs, chroma, options);
    if (!e.code) {
        count = heif_image_get_decoding_warnings(*img, 0, NULL, 0);
        assert(count >= 0 && count <= 256);
        assert(heif_image_get_decoding_warnings(*img, 0, warnings, 256) == count);
    }
    return e;
}

#define heif_context_read_from_memory_without_copy stream_read
#define heif_decode_image(handle, image, cs, cr, opts) stream_decode(handle, image, cs, cr, opts)
#define main single_file
#include "client.c"
#undef main

int main(int argc, char **argv) {
    if (argc != 4 || (strcmp(argv[3], "1") && strcmp(argv[3], "2"))) return 2;
    reader = (heif_reader) {
        .reader_api_version = atoi(argv[3]),
        .get_position = tell_callback, .read = read_callback, .seek = seek_callback,
        .wait_for_file_size = wait_callback,
        .request_range = argv[3][0] == '2' ? request_callback : NULL
    };
    argv[3] = "borrow";
    int result = single_file(argc, argv);
    if (result) return result;
    printf("%zu,%zu,%zu,%zu,", input.reads, input.at_metadata, input.bytes_read, input.ranges);
    // The warning message belongs to the image. Only compare value fields after release.
    for (int i = 0; i < count; i++) printf("%s%d/%d", i ? " " : "", warnings[i].code, warnings[i].subcode);
    putchar('\n');
    return 0;
}
