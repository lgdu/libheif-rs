// SPDX-License-Identifier: LGPL-3.0-or-later
// Run via bash benchmarks/c-api/p134_tracks.sh after native.sh optional.
#include "author.h"
#include <libheif/heif_sequences.h>
#ifdef __cplusplus
#include <libheif/heif_cxx.h>
#endif

static heif_image *picture(int alpha, int i) {
    heif_image *img = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_RGB, alpha ? heif_chroma_interleaved_RGBA
                                                            : heif_chroma_interleaved_RGB, &img));
    OK(heif_image_add_plane(img, heif_channel_interleaved, 64, 64, 8));
    size_t stride;
    uint8_t *p = heif_image_get_plane2(img, heif_channel_interleaved, &stride);
    fill(p, stride, 64, 64, 3 + alpha);
    for (int y = 0; y < 64; y++)
        for (int x = 0; x < 64; x++)
            p[y * stride + (3 + alpha) * x] = (uint8_t)(85 * i);
    heif_image_set_duration(img, 40 + i);
    return img;
}

static void ids(heif_context *ctx, int reading) {
    uint32_t list[16];
    int count = heif_context_number_of_sequence_tracks(ctx);
    assert(count >= 4 && count <= 16);
    heif_context_get_track_ids(ctx, list);
    printf("ids");
    for (int i = 0; i < count; ++i) {
        heif_track *t = heif_context_get_track(ctx, list[i]);
        assert(t && heif_track_get_id(t) == list[i]);
        printf(" %u", list[i]);
        if (reading) printf(".%08x", heif_track_get_track_handler_type(t));
        heif_track_release(t);
    }
    puts("");
}

// The metadata tracks are opened before Alpha is discovered. The second
// image sequence is opened after it. No precomputed contiguous group IDs.
static void write_movie(const char *path, int avif, int alpha) {
    heif_context *ctx = heif_context_alloc();
    heif_context_set_unif(ctx, 1);
    heif_encoder *enc = NULL;
    OK(heif_context_get_encoder_for_format(ctx, avif ? heif_compression_AV1
                                                    : heif_compression_HEVC, &enc));
    heif_image *base = picture(0, 0);
    heif_image_handle *cover = NULL;
    OK(heif_context_encode_image(ctx, base, enc, NULL, &cover));
    printf("cover %u\n", heif_image_handle_get_item_id(cover));
    heif_image_handle_release(cover);
    heif_image_release(base);
    heif_context_set_sequence_timescale(ctx, 1000);
    heif_context_set_number_of_sequence_repetitions(ctx, 2);
    heif_track_options *o = heif_track_options_alloc();
    heif_track_options_set_timescale(o, 1000);
    heif_sequence_encoding_options *s = heif_sequence_encoding_options_alloc();
    s->gop_structure = heif_sequence_gop_structure_intra_only;
    s->save_alpha_channel = 1;
    heif_track *first = NULL, *other = NULL, *m[2] = { NULL, NULL };
    OK(heif_context_add_visual_sequence_track(ctx, 64, 64, heif_track_type_image_sequence, o, s, &first));
    for (int j = 0; j < 2; ++j) {
        OK(heif_context_add_uri_metadata_sequence_track(ctx, uri, o, &m[j]));
        heif_track_add_reference_to_track(m[j], TAG("zzzz"), first);
        heif_track_add_reference_to_track(m[j], TAG("cdsc"), first);
    }
    for (int i = 0; i < 3; ++i) {
        heif_image *frame = picture(alpha, i);
        OK(heif_track_encode_sequence_image(first, frame, enc, s));
        heif_image_release(frame);
        heif_raw_sequence_sample *raw = heif_raw_sequence_sample_alloc();
        OK(heif_raw_sequence_sample_set_data(raw, blob, sizeof blob));
        heif_raw_sequence_sample_set_duration(raw, 40 + i);
        for (int j = 0; j < 2; ++j) {
            OK(heif_track_add_raw_sequence_sample(m[j], raw));
        }
        heif_raw_sequence_sample_release(raw);
    }
    OK(heif_track_encode_end_of_sequence(first, enc));
    OK(heif_context_add_visual_sequence_track(ctx, 64, 64, heif_track_type_video, o, s, &other));
    heif_track_add_reference_to_track(m[0], TAG("cdsc"), other);
    heif_track_add_reference_to_track(m[0], TAG("cdsc"), first);
    heif_image *frame = picture(0, 1);
    heif_image_set_duration(frame, 123);
    OK(heif_track_encode_sequence_image(other, frame, enc, s));
    OK(heif_track_encode_end_of_sequence(other, enc));
    heif_image_release(frame);
    ids(ctx, 0);
    OK(heif_context_write_to_file(ctx, path));
    heif_encoder_release(enc);
    heif_track_release(first);
    heif_track_release(other);
    heif_track_release(m[0]);
    heif_track_release(m[1]);
    heif_sequence_encoding_options_release(s);
    heif_track_options_release(o);
    heif_context_free(ctx);
}

static void inspect(heif_context *ctx, int toggle) {
    ids(ctx, 1);
    uint32_t list[16];
    heif_context_get_track_ids(ctx, list);
    heif_track *def = heif_context_get_track(ctx, 0);
    assert(def && !heif_context_get_track(ctx, 0xfffffffeu));
    printf("default %u\n", heif_track_get_id(def));
    heif_track_release(def);
    for (int n = 0; n < heif_context_number_of_sequence_tracks(ctx); ++n) {
        heif_track *t = heif_context_get_track(ctx, list[n]);
        heif_track *alias = heif_context_get_track(ctx, list[n]);
        uint32_t kind = heif_track_get_track_handler_type(t);
        const char *urn = heif_track_get_auxiliary_info_type_urn(t);
        printf("track %u %u %u %d %d %s", list[n], heif_track_get_timescale(t),
               heif_track_get_number_of_repetitions(t), heif_track_has_alpha_channel(t),
               (int)heif_track_get_auxiliary_info_type(t), urn ? urn : "-");
        if (urn) heif_string_release(urn);
        const char *location = NULL;
        heif_error status = heif_track_get_urim_sample_entry_uri_of_first_cluster(t, &location);
        printf(" uri=%d/%d.%s", status.code, status.subcode, location ? location : "-");
        if (location) heif_string_release(location);
        uint32_t types[8], targets[16];
        size_t k = heif_track_get_number_of_track_reference_types(t);
        assert(k <= 8);
        if (k) heif_track_get_track_reference_types(t, types);
        for (size_t i = 0; i < k; ++i) {
            size_t count = heif_track_get_number_of_track_reference_of_type(t, types[i]);
            assert(count && count <= 16);
            assert(heif_track_get_references_from_track(t, types[i], targets) == count);
            printf(" %08x", types[i]);
            for (size_t j = 0; j < count; ++j) printf(".%u", targets[j]);
        }
        for (size_t cap = 0; cap < 3; ++cap) {
            size_t count = heif_track_find_referring_tracks(t, TAG("cdsc"), cap ? targets : NULL, cap);
            assert(count <= cap);
            printf(" reverse");
            for (size_t j = 0; j < count; ++j) printf(".%u", targets[j]);
        }
        puts("");
        if (kind == heif_track_type_metadata) {
            uint16_t w = 0;
            heif_error e = heif_track_get_image_resolution(t, &w, NULL);
            printf("resolution %d/%d", e.code, e.subcode);
            for (int i = 0; i <= 8; ++i) {
                heif_raw_sequence_sample *sample = NULL;
                e = heif_track_get_next_raw_sequence_sample(i % 2 ? alias : t, &sample);
                if (e.code) {
                    assert(e.code == heif_error_End_of_sequence);
                    printf(" end=%d\n", e.code);
                    break;
                }
                assert(i < 8 && sample);
                printf(" %u", heif_raw_sequence_sample_get_duration(sample));
                heif_raw_sequence_sample_release(sample);
            }
        } else if (kind != heif_track_type_auxiliary) {
            heif_decoding_options *opts = heif_decoding_options_alloc();
            for (int i = 0; i <= 9; ++i) {
                opts->ignore_sequence_editlist = toggle && (i == 0 || i == 3);
                heif_image *img = NULL;
                heif_error e = heif_track_decode_next_image(i % 2 ? alias : t, &img,
                    heif_colorspace_undefined, heif_chroma_undefined, opts);
                if (e.code) {
                    printf("end=%d/%d\n", e.code, e.subcode);
                    assert(e.code == heif_error_End_of_sequence);
                    if (toggle && i == 3) continue;
                    break;
                }
                assert(i < 9 && img);
                uint32_t hash = 2166136261u;
                const enum heif_channel planes[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha};
                for (unsigned p = 0; p < 4; ++p) {
                    enum heif_channel ch = planes[p];
                    if (!heif_image_has_channel(img, ch)) continue;
                    size_t stride;
                    const uint8_t *px = heif_image_get_plane_readonly2(img, ch, &stride);
                    assert(px && heif_image_get_bits_per_pixel_range(img, ch) == 8);
                    for (int y = 0; y < heif_image_get_height(img, ch); ++y)
                        for (int x = 0; x < heif_image_get_width(img, ch); ++x)
                            hash = (hash ^ px[y * stride + x]) * 16777619u;
                }
                printf("frame %u %08x\n", heif_image_get_duration(img), hash);
                heif_image_release(img);
            }
            heif_decoding_options_free(opts);
        }
        heif_track_release(t);
        heif_track_release(alias);
    }
}

static void read_movie(const char *path, int mode) {
#ifdef __cplusplus
    heif::Context owner;
    owner.read_from_file(path);
    auto handle = owner.get_primary_image_handle();
    assert(handle.get_width() == 64 && owner.get_primary_image_ID() == 1);
    heif_context *ctx = heif_image_handle_get_context(handle.get_raw_image_handle());
#else
    heif_context *ctx = heif_context_alloc();
    if (mode == 2) heif_context_get_security_limits(ctx)->max_sequence_frames = 4;
    OK(heif_context_read_from_file(ctx, path, NULL));
#endif
    assert(ctx);
    inspect(ctx, mode == 1);
    heif_context_free(ctx);
}

int main(int argc, char **argv) {
    assert(argc == 5);
    init(argv[1]);
    if (!strcmp(argv[2], "read")) read_movie(argv[3], atoi(argv[4]));
    else write_movie(argv[3], !strcmp(argv[2], "avif"), atoi(argv[4]));
    heif_deinit();
    return 0;
}
