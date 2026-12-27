// SPDX-License-Identifier: LGPL-3.0-or-later
// Test the packet delivered to a decoder separately from native pixel output.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>

static FILE *sink;
static unsigned pushes, images;
static void packet(const void *data, size_t size) {
    assert(data && size && size <= 65535);
    assert(fputc((int)(size >> 8), sink) != EOF && fputc((int)(size & 255), sink) != EOF);
    assert(fwrite(data, 1, size, sink) == size);
    pushes++;
}
static const char *name(void) { return "p141d-nal"; }
static int accepts(heif_compression_format f) {
    return (f == heif_compression_HEVC || f == heif_compression_AVC || f == heif_compression_VVC) ? 200 : 0;
}
static int accepts2(const heif_decoder_plugin_compressed_format_description *d) {
    return accepts(d->format);
}
static heif_error start(void **state) {
    *state = calloc(1, sizeof(int));
    assert(*state);
    return heif_error_success;
}
static heif_error start2(void **state, const heif_decoder_plugin_options *o) {
    assert(accepts(o->format));
    return start(state);
}
static heif_error feed(void *state, const void *bytes, size_t n, uintptr_t user) {
    (void)user;
    packet(bytes, n);
    (*(int *)state)++;
    return heif_error_success;
}
static heif_error flush(void *state) {
    (void)state;
    return heif_error_success;
}
static heif_error next(void *state, heif_image **im, uintptr_t *user, const heif_security_limits *limits) {
    (void)limits;
    if (!*(int *)state) return heif_error_success;
    (*(int *)state)--;
    if (user) *user = 0;
    OK(heif_image_create(64, 64, heif_colorspace_monochrome, heif_chroma_monochrome, im));
    OK(heif_image_add_plane(*im, heif_channel_Y, 64, 64, 8));
    size_t stride;
    uint8_t *y = heif_image_get_plane2(*im, heif_channel_Y, &stride);
    fill(y, stride, 64, 64, 1);
    return heif_error_success;
}
static heif_decoder_plugin plugin = {
    .plugin_api_version = 6,
    .id_name = "p141d-nal",
    .get_plugin_name = name,
    .does_support_format = accepts,
    .does_support_format2 = accepts2,
    .new_decoder = start,
    .new_decoder2 = start2,
    .free_decoder = free,
    .push_data2 = feed,
    .flush_data = flush,
    .decode_next_image2 = next
};

static void output(heif_image *im, int native) {
    if (native) {
        size_t stride;
        const uint8_t *y = heif_image_get_plane_readonly2(im, heif_channel_Y, &stride);
        assert(y && stride >= 64 && heif_image_get_width(im, heif_channel_Y) == 64 &&
               heif_image_get_height(im, heif_channel_Y) == 64);
        for (unsigned j = 0; j < 64; ++j) assert(fwrite(y + j * stride, 1, 64, sink) == 64);
    }
    images++;
    heif_image_release(im);
}

int main(int argc, char **argv) {
    assert(argc == 6);
    init(argv[1]);
    int still = !strcmp(argv[2], "still");
    int native = !strcmp(argv[3], "native");
    int raw = !strcmp(argv[3], "raw");
    sink = fopen(argv[5], "wb");
    assert(sink);
    heif_context *c = heif_context_alloc();
    heif_decoding_options *o = heif_decoding_options_alloc();
    if (!native && !raw) {
        OK(heif_register_decoder_plugin(&plugin));
        o->decoder_id = plugin.id_name;
    }
    heif_error e = heif_context_read_from_file(c, argv[4], NULL);
    if (!e.code && still) {
        heif_image_handle *h = NULL;
        OK(heif_context_get_primary_image_handle(c, &h));
        heif_image *im = NULL;
        e = heif_decode_image(h, &im, heif_colorspace_undefined, heif_chroma_undefined, o);
        if (!e.code) output(im, native);
        heif_image_handle_release(h);
    } else if (!e.code) {
        heif_track *t = heif_context_get_track(c, 0);
        assert(t);
        for (unsigned i = 0; i < 8; i++) {
            if (raw) {
                heif_raw_sequence_sample *s = NULL;
                e = heif_track_get_next_raw_sequence_sample(t, &s);
                if (e.code) break;
                size_t size;
                const uint8_t *data = heif_raw_sequence_sample_get_data(s, &size);
                packet(data, size);
                heif_raw_sequence_sample_release(s);
            } else {
                heif_image *im = NULL;
                e = heif_track_decode_next_image(t, &im, heif_colorspace_undefined, heif_chroma_undefined, o);
                if (e.code) break;
                output(im, native);
            }
        }
        heif_track_release(t);
    }
    printf("%u,%u,%d/%d\n", images, pushes, e.code, e.subcode);
    heif_decoding_options_free(o);
    heif_context_free(c);
    heif_deinit();
    assert(!fclose(sink));
    return 0;
}
