// SPDX-License-Identifier: LGPL-3.0-or-later
#include "sensor_fixture.h"
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>

// A single-threaded synthetic v6 plugin. No codec, frame delivered on poll N+1.
static int waiting, polls, flushed, freed, calls;

static int legacy(heif_compression_format f) { return f == heif_compression_AV1; }
static int accepts(const heif_decoder_plugin_compressed_format_description *d) {
    return d->format == heif_compression_AV1;
}
static const char *name(void) { return "delayed test decoder"; }
static heif_error open_legacy(void **out) {
    *out = &calls;
    return heif_error_success;
}
static heif_error create(void **out, const heif_decoder_plugin_options *opts) {
    assert(opts->format == heif_compression_AV1 && opts->strict_decoding && opts->num_threads == 2);
    *out = &calls;
    return heif_error_success;
}
static heif_error push(void *p, const void *bytes, size_t size, uintptr_t user) {
    (void)user;
    assert(p == &calls && size && bytes);
    calls++;
    return heif_error_success;
}
static heif_error finish(void *p) {
    assert(p == &calls && calls);
    flushed++;
    return heif_error_success;
}
static void release(void *p) {
    assert(p == &calls);
    freed++;
}
static heif_error delayed(void *p, heif_image **out, uintptr_t *u, const heif_security_limits *limits) {
    (void)limits;
    assert(p == &calls && flushed == 1 && !freed);
    if (u)
        *u = 0;
    *out = NULL;
    if (++polls > waiting) {
        OK(heif_image_create(64, 64, heif_colorspace_monochrome, heif_chroma_monochrome, out));
        OK(heif_image_add_plane(*out, heif_channel_Y, 64, 64, 8));
        size_t stride;
        uint8_t *data = heif_image_get_plane2(*out, heif_channel_Y, &stride);
        fill(data, stride, 64, 64, 1);
    }
    return heif_error_success;
}
static heif_decoder_plugin decoder = {.plugin_api_version = 6,
                                      .id_name = "fixture-decode",
                                      .get_plugin_name = name,
                                      .does_support_format = legacy,
                                      .does_support_format2 = accepts,
                                      .new_decoder = open_legacy,
                                      .new_decoder2 = create,
                                      .free_decoder = release,
                                      .push_data2 = push,
                                      .flush_data = finish,
                                      .decode_next_image2 = delayed};

static void drain(heif_image_handle *h) {
    OK(heif_register_decoder_plugin(&decoder));
    heif_decoding_options *o = heif_decoding_options_alloc();
    o->decoder_id = "fixture-decode";
    o->strict_decoding = 1;
    o->num_codec_threads = 2;
    for (waiting = 48; waiting <= 50; waiting++) {
        flushed = polls = calls = freed = 0;
        heif_image *im = NULL;
        heif_error e = heif_decode_image(h, &im, heif_colorspace_monochrome, heif_chroma_monochrome, o);
        printf("delay-%d,%d/%d polls=%d flush=%d free=%d\n", waiting, e.code, e.subcode, polls, flushed, freed);
        assert(flushed == 1 && freed == 1 && calls && polls == (waiting < 50 ? waiting + 1 : 50));
        if (waiting == 50) {
            assert(e.code == heif_error_Decoder_plugin_error && !e.subcode && !im);
        } else {
            OK(e);
            int stride;
            const uint8_t *y = heif_image_get_plane_readonly(im, heif_channel_Y, &stride);
            assert(y && stride >= 64 && y[2 * stride + 1] == 17);
            heif_image_release(im);
        }
    }
    heif_decoding_options_free(o);
}

static void write_image(heif_context *ctx, const char *fmt, const char *path) {
    heif_image *im = sensor_image();
    heif_encoder *enc = NULL;
    heif_compression_format codec = !strcmp(fmt, "avif")   ? heif_compression_AV1
                                    : !strcmp(fmt, "heic") ? heif_compression_HEVC
                                                           : heif_compression_uncompressed;
    OK(heif_context_get_encoder_for_format(ctx, codec, &enc));
    if (codec == heif_compression_HEVC)
        OK(heif_encoder_set_parameter(enc, "x265:pools", "none"));
    OK(heif_context_encode_image(ctx, im, enc, NULL, NULL));
    OK(heif_context_write_to_file(ctx, path));
    heif_encoder_release(enc);
    heif_image_release(im);
}

// One visual sample spans the metadata track. Keep its time base at 1/1
// for libaom versions requiring numerator <= denominator.
enum { packets = 1024, timescale = packets * 3 / 2 };
static size_t payload(uint32_t i, uint8_t *p) {
    size_t len = 16 + i % 257;
    for (size_t j = 0; j < len; ++j)
        p[j] = (uint8_t)(i + j * 31);
    p[0] = (uint8_t)(i >> 8);
    return len;
}

static void write_track(heif_context *ctx, const char *file) {
    heif_encoder *enc = NULL;
    OK(heif_context_get_encoder_for_format(ctx, heif_compression_AV1, &enc));
    heif_context_set_sequence_timescale(ctx, timescale);
    heif_track_options *opts = heif_track_options_alloc();
    heif_track_options_set_timescale(opts, timescale);
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->gop_structure = heif_sequence_gop_structure_intra_only;
    heif_track *v = NULL, *m = NULL;
    OK(heif_context_add_visual_sequence_track(ctx, 64, 64, heif_track_type_image_sequence, opts, so, &v));
    OK(heif_context_add_uri_metadata_sequence_track(ctx, uri, opts, &m));
    heif_track_add_reference_to_track(m, TAG("cdsc"), v);
    heif_image *im = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &im));
    OK(heif_image_add_plane(im, heif_channel_interleaved, 64, 64, 8));
    size_t stride;
    uint8_t *data = heif_image_get_plane2(im, heif_channel_interleaved, &stride);
    fill(data, stride, 64, 64, 3);
    heif_image_set_duration(im, timescale);
    OK(heif_track_encode_sequence_image(v, im, enc, so));
    heif_image_release(im);
    uint8_t bytes[272];
    for (uint32_t i = 0; i < packets; ++i) {
        heif_raw_sequence_sample *s = heif_raw_sequence_sample_alloc();
        size_t n = payload(i, bytes);
        OK(heif_raw_sequence_sample_set_data(s, bytes, n));
        heif_raw_sequence_sample_set_duration(s, 1 + i % 2);
        OK(heif_track_add_raw_sequence_sample(m, s));
        heif_raw_sequence_sample_release(s);
    }
    OK(heif_track_encode_end_of_sequence(v, enc));
    OK(heif_context_write_to_file(ctx, file));
    heif_encoder_release(enc);
    heif_track_release(v);
    heif_track_release(m);
    heif_track_options_release(opts);
    heif_sequence_encoding_options_release(so);
}

static void read_track(heif_context *ctx, const char *file) {
    OK(heif_context_read_from_file(ctx, file, NULL));
    assert(heif_context_number_of_sequence_tracks(ctx) == 2);
    uint32_t ids[2];
    heif_context_get_track_ids(ctx, ids);
    heif_track *m = heif_context_get_track(ctx, ids[1]);
    assert(m && heif_track_get_track_handler_type(m) == heif_track_type_metadata);
    uint8_t bytes[272];
    heif_raw_sequence_sample *first = NULL;
    for (uint32_t i = 0; i < packets; ++i) {
        heif_raw_sequence_sample *s = NULL;
        OK(heif_track_get_next_raw_sequence_sample(m, &s));
        size_t n;
        const uint8_t *data = heif_raw_sequence_sample_get_data(s, &n);
        assert(n == payload(i, bytes) && !memcmp(data, bytes, n));
        assert(heif_raw_sequence_sample_get_duration(s) == 1 + i % 2);
        if (i)
            heif_raw_sequence_sample_release(s);
        else
            first = s;
    }
    heif_raw_sequence_sample *end = NULL;
    heif_error e = heif_track_get_next_raw_sequence_sample(m, &end);
    assert(e.code == heif_error_End_of_sequence && !end);
    heif_track_release(m);
    size_t n;
    const uint8_t *data = heif_raw_sequence_sample_get_data(first, &n);
    assert(n == payload(0, bytes) && !memcmp(data, bytes, n));
    heif_raw_sequence_sample_release(first);
    printf("metadata-%d,%d packets bytes=ok durations=ok end=%d\n", packets, packets, e.code);
}

int main(int argc, char **argv) {
    assert(argc == 5);
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    if (!strcmp(argv[3], "sequence")) {
        if (!strcmp(argv[2], "write"))
            write_track(ctx, argv[4]);
        else
            read_track(ctx, argv[4]);
    } else if (!strcmp(argv[2], "write")) {
        write_image(ctx, argv[3], argv[4]);
    } else {
        OK(heif_context_read_from_file(ctx, argv[4], NULL));
        heif_image_handle *h = NULL;
        OK(heif_context_get_primary_image_handle(ctx, &h));
        heif_image *im = NULL;
        OK(heif_decode_image(h, &im, heif_colorspace_undefined, heif_chroma_undefined, NULL));
        verify_tables(im, argv[3], !strcmp(argv[3], "unci"));
        heif_image_release(im);
        if (!strcmp(argv[3], "avif")) {
            // Upstream caches the selected decoder on the loaded item.
            heif_image_handle_release(h);
            OK(heif_context_read_from_file(ctx, argv[4], NULL));
            OK(heif_context_get_primary_image_handle(ctx, &h));
            drain(h);
        }
        heif_image_handle_release(h);
    }
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
