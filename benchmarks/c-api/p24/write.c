// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise the unmodified public writer v1 ABI including reuse after a failed call.
#include "../author.h"
#include <libheif/heif_sequences.h>
#include <stdint.h>

struct source {
    uint8_t *p;
    size_t pos, size;
};
static int64_t position(void *u) { return (int64_t)((struct source *)u)->pos; }
static int read_at(void *out, size_t n, void *u) {
    struct source *s = u;
    if (n > s->size - s->pos)
        return 1;
    memcpy(out, s->p + s->pos, n);
    s->pos += n;
    return 0;
}
static int seek_to(int64_t pos, void *u) {
    struct source *s = u;
    if (pos < 0 || (uint64_t)pos > s->size)
        return 1;
    s->pos = (size_t)pos;
    return 0;
}
static enum heif_reader_grow_status available(int64_t n, void *u) {
    return n >= 0 && (uint64_t)n <= ((struct source *)u)->size
        ? heif_reader_grow_status_size_reached : heif_reader_grow_status_size_beyond_eof;
}

struct sink {
    FILE *fp;
    heif_context *owner;
    int calls;
};
static heif_error receive(heif_context *ctx, const void *p, size_t n, void *u) {
    struct sink *s = u;
    assert(ctx == s->owner && n && p);
    ++s->calls;
    (void)heif_context_get_number_of_top_level_images(ctx);
    if (!s->fp)
        return (heif_error){heif_error_Encoding_error, heif_suberror_Cannot_write_output_data,
                            "deliberate failure"};
    assert(fwrite(p, 1, n, s->fp) == n);
    return (heif_error){heif_error_Ok, heif_suberror_Unspecified, NULL};
}

static void status(heif_error e) { printf("%d/%d,", e.code, e.subcode); }

int main(int argc, char **argv) {
    assert(argc == 5);
    init(argv[1]);
    heif_context *c = heif_context_alloc();
    struct source s = {0};
    FILE *f = fopen("source.bin", "rb");
    assert(f && !fseek(f, 0, SEEK_END));
    long n = ftell(f);
    assert(n > 0 && !fseek(f, 0, SEEK_SET));
    s.p = malloc((size_t)n);
    s.size = (size_t)n;
    assert(s.p && fread(s.p, 1, s.size, f) == s.size && !fclose(f));
    heif_reader reader = { .reader_api_version = 1, .get_position = position,
        .read = read_at, .seek = seek_to, .wait_for_file_size = available };
    heif_error e;
    if (!strcmp(argv[2], "reader"))
        e = heif_context_read_from_reader(c, &reader, &s, NULL);
    else if (!strcmp(argv[2], "file"))
        e = heif_context_read_from_file(c, "source.bin", NULL);
    else if (!strcmp(argv[2], "borrow"))
        e = heif_context_read_from_memory_without_copy(c, s.p, s.size, NULL);
    else
        e = heif_context_read_from_memory(c, s.p, s.size, NULL);
    status(e);
    if (!e.code) {
        const unsigned id = (unsigned)atoi(argv[4]);
        const char *mode = argv[3];
        if (!strcmp(mode, "edit") || !strcmp(mode, "restore") || !strcmp(mode, "xmp")) {
            heif_image_handle *h = NULL;
            OK(heif_context_get_image_handle(c, id, &h));
            if (!strcmp(mode, "edit")) {
                status(heif_context_set_primary_image(c, h));
                heif_context_add_compatible_brand(c, TAG("p024"));
                heif_context_add_compatible_brand(c, TAG("p024"));
                heif_image_handle_set_pixel_aspect_ratio(h, 8, 7);
            }
            if (strcmp(mode, "xmp")) {
                const heif_content_light_level a = {1250, 375}, b = {1000, 400};
                heif_image_handle_set_content_light_level(h, &a);
                if (!strcmp(mode, "restore"))
                    heif_image_handle_set_content_light_level(h, &b);
            }
            if (strcmp(mode, "restore"))
                status(heif_context_add_XMP_metadata2(c, h, xmp, sizeof xmp - 1,
                                                        getenv("P24_HEADER") ? heif_metadata_compression_deflate
                                                                            : heif_metadata_compression_off));
            heif_image_handle_release(h);
        } else if (!strcmp(mode, "brand"))
            heif_context_add_compatible_brand(c, TAG("p024"));
        else if (!strcmp(mode, "mini"))
            heif_context_set_write_mini_format(c, 1);
        else if (!strcmp(mode, "limit"))
            heif_context_get_security_limits(c)->max_memory_block_size = s.size + 32;
        heif_writer w = {1, receive};
        struct sink dst = {NULL, c, 0};
        status(heif_context_write(c, &w, &dst));
        printf("%d,", dst.calls);
        dst.fp = fopen("stream.bin", "wb");
        assert(dst.fp);
        dst.calls = 0;
        status(heif_context_write(c, &w, &dst));
        assert(!fclose(dst.fp));
        status(heif_context_write_to_file(c, "missing-parent/file.bin"));
        status(heif_context_write_to_file(c, "written.bin"));
        printf("%d", dst.calls);
    }
    putchar('\n');
    heif_context_free(c);
    heif_deinit();
    free(s.p);
    return 0;
}
