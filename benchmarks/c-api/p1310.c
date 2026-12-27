// SPDX-License-Identifier: LGPL-3.0-or-later
#include "author.h"
#include <libheif/heif_components.h>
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

static const float gain[] = {1, 2, 3.25f, 4}, offset[] = {-1, 0, 1, 2.5f};
static const uint32_t rows[] = {7, 12}, cols[] = {15};
static const heif_bad_pixel defects[] = {{3, 2}, {22, 11}};

static void add_tables(heif_image *im) {
    uint32_t ids[3];
    assert(heif_image_get_number_of_used_components(im) == 3);
    heif_image_get_used_component_ids(im, ids);
    assert(ids[0] == 1 && ids[1] == 2 && ids[2] == 3);
    uint32_t rb[] = {ids[2], ids[0], ids[2]};
    float angles[] = {0, 45, 90, heif_polarization_angle_no_filter()}, green[] = {135};
    OK(heif_image_add_polarization_pattern(im, 3, rb, 2, 2, angles));
    OK(heif_image_add_polarization_pattern(im, 1, ids + 1, 1, 1, green));
    OK(heif_image_add_sensor_bad_pixels_map(im, 0, NULL, 1, 2, rows, 1, cols, 2, defects));
    OK(heif_image_add_sensor_nuc(im, 3, rb, 0, 2, 2, gain, offset));
    assert(heif_image_get_number_of_polarization_patterns(im) == 2 &&
           heif_image_get_number_of_sensor_bad_pixels_maps(im) == 1 &&
           heif_image_get_number_of_sensor_nucs(im) == 1);
}

static void verify_tables(const heif_image *im, const char *fmt) {
    int pol = heif_image_get_number_of_polarization_patterns(im);
    int bad = heif_image_get_number_of_sensor_bad_pixels_maps(im);
    int nuc = heif_image_get_number_of_sensor_nucs(im);
    printf("sensor-%s,pol=%d bad=%d nuc=%d", fmt, pol, bad, nuc);
    if (strcmp(fmt, "unci")) {
        assert(!pol && !bad && !nuc);
        puts("");
        return;
    }
    assert(pol == 2 && bad == 1 && nuc == 1);
    assert(heif_image_get_component_channel(im, 1) == heif_channel_R);
    assert(heif_image_get_component_channel(im, 2) == heif_channel_G);
    assert(heif_image_get_component_channel(im, 3) == heif_channel_B);
    uint32_t n, ids[2], nr, nc, np, rr[2], cc[1], w, h;
    int applied;
    uint16_t pw, ph;
    float data[4], offsets[4];
    heif_bad_pixel px[2];
    OK(heif_image_get_polarization_pattern_info(im, 0, &n, &pw, &ph));
    assert(n == 2 && pw == 2 && ph == 2);
    OK(heif_image_get_polarization_pattern_data(im, 0, ids, data));
    assert(ids[0] == 1 && ids[1] == 3);
    assert(data[0] == 0 && data[1] == 45 && data[2] == 90 && heif_polarization_angle_is_no_filter(data[3]));
    OK(heif_image_get_polarization_pattern_info(im, 1, &n, &pw, &ph));
    assert(n == 1 && pw == 1 && ph == 1);
    OK(heif_image_get_polarization_pattern_data(im, 1, ids, data));
    assert(ids[0] == 2 && data[0] == 135);
    assert(heif_image_get_polarization_pattern_index_for_component(im, 2) == 1);
    OK(heif_image_get_sensor_bad_pixels_map_info(im, 0, &n, &applied, &nr, &nc, &np));
    assert(!n && applied == 1 && nr == 2 && nc == 1 && np == 2);
    OK(heif_image_get_sensor_bad_pixels_map_data(im, 0, NULL, rr, cc, px));
    assert(!memcmp(rr, rows, sizeof rows) && !memcmp(cc, cols, sizeof cols));
    for (int k = 0; k < 2; k++)
        assert(px[k].row == defects[k].row && px[k].column == defects[k].column);
    OK(heif_image_get_sensor_nuc_info(im, 0, &n, &applied, &w, &h));
    assert(n == 2 && !applied && w == 2 && h == 2);
    OK(heif_image_get_sensor_nuc_data(im, 0, ids, data, offsets));
    assert(ids[0] == 1 && ids[1] == 3);
    assert(!memcmp(data, gain, sizeof gain) && !memcmp(offsets, offset, sizeof offset));
    puts(" ids=1+3/2/all/1+3 angles=ok defects=ok gains=ok offsets=ok");
}

static void write_image(heif_context *ctx, const char *fmt, const char *path) {
    heif_image *im = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_444, &im));
    for (int c = heif_channel_R; c <= heif_channel_B; ++c) {
        OK(heif_image_add_plane(im, c, 64, 64, 8));
        size_t stride;
        uint8_t *p = heif_image_get_plane2(im, c, &stride);
        fill(p, stride, 64, 64, 1);
    }
    add_tables(im);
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
        verify_tables(im, argv[3]);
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
