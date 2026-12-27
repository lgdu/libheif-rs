// SPDX-License-Identifier: LGPL-3.0-or-later
// Replay independently generated packets after a two-frame delay. Only the
// callback protocol is synthetic. Both decoders must accept the result.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>

static unsigned starts, submitted, emitted, drains, frees, part, ready;
static int hevc;
static const char *mode;
static FILE *input;
static heif_track *callback_track;
static void inspect_track(void) {
    if (callback_track) assert(heif_track_get_id(callback_track) == 1);
}
static uint8_t data[65536];
static const char *name(void) { return "P14.1 deferred encoder"; }
static heif_error create(void **out) {
    *out = calloc(1, 1);
    assert(*out);
    return heif_error_success;
}
static void destroy(void *p) { free(p); ++frees; }
static void query(void *p, heif_colorspace *space, heif_chroma *chroma) {
    inspect_track();
    assert(p);
    *space = heif_colorspace_YCbCr;
    *chroma = heif_chroma_420;
}
static heif_error start(void *p, const heif_image *im, heif_image_input_class cls,
                        uint32_t n, uint32_t d, const heif_sequence_encoding_options *opts) {
    inspect_track();
    assert(p && im && cls == heif_image_input_class_normal && n == 40 && d == 1000);
    assert(opts && opts->gop_structure == (!strcmp(mode,"reorder") ? heif_sequence_gop_structure_unrestricted : heif_sequence_gop_structure_intra_only));
    ++starts;
    return heif_error_success;
}
static heif_error frame(void *p, const heif_image *im, uintptr_t nr) {
    inspect_track();
    assert(p && im && starts == 1 && nr == submitted && !drains);
    assert(heif_image_get_duration(im) == 40 + nr && heif_image_get_chroma_format(im) == heif_chroma_420);
    ++submitted;
    ready = submitted > 2;
    return heif_error_success;
}
static heif_error end(void *p) {
    inspect_track();
    assert(p && starts == 1 && submitted == 4 && ++drains <= 4);
    if (!strcmp(mode, "error"))
        return (heif_error){heif_error_Encoder_plugin_error, heif_suberror_Unspecified, "drain failed"};
    ready = submitted > emitted && strcmp(mode, "short");
    return heif_error_success;
}
static heif_error packet(void *p, uint8_t **bytes, int *size, uintptr_t *nr, int *key, int *more) {
    inspect_track();
    assert(p && bytes && size && nr);
    if (!ready) {
        *bytes = NULL;
        *size = 0;
        return heif_error_success;
    }
    if (!part) {
        int count = fgetc(input);
        assert(count > 0 && count < 32);
        part = (unsigned)count;
    }
    int hi = fgetc(input), lo = fgetc(input);
    assert(hi >= 0 && lo >= 0);
    *size = hi * 256 + lo;
    assert(*size && fread(data, 1, (size_t)*size, input) == (size_t)*size);
    *bytes = data;
    *nr = emitted;
    if (!strcmp(mode, "duplicate") && emitted == 2) *nr = 0;
    if (!strcmp(mode, "range") && emitted == 2) *nr = 100;
    if (!strcmp(mode, "reorder") && (emitted == 1 || emitted == 2)) *nr = 3 - emitted;
    if (key) *key = strcmp(mode,"implicit") != 0;
    if (more) *more = part > 1;
    if (!--part) { ready = 0; ++emitted; }
    return heif_error_success;
}
static heif_encoder_plugin plugin = {
    .plugin_api_version = 4, .id_name = "deferred", .priority = 9999,
    .supports_lossy_compression = 1, .get_plugin_name = name, .new_encoder = create,
    .free_encoder = destroy, .query_input_colorspace2 = query, .start_sequence_encoding = start,
    .encode_sequence_frame = frame, .end_sequence_encoding = end, .get_compressed_data2 = packet,
    .does_indicate_keyframes = 1
};
static void encode(heif_context *ctx, const char *file) {
    plugin.compression_format = hevc ? heif_compression_HEVC : heif_compression_AV1;
    OK(heif_register_encoder_plugin(&plugin));
    heif_encoder *enc = NULL;
    OK(heif_context_get_encoder_for_format(ctx, plugin.compression_format, &enc));
    assert(!strcmp(heif_encoder_get_name(enc), name()));
    heif_track_options *o = heif_track_options_alloc();
    heif_track_options_set_timescale(o, 1000);
    heif_context_set_sequence_timescale(ctx, 1000);
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->gop_structure = !strcmp(mode,"reorder") ? heif_sequence_gop_structure_unrestricted : heif_sequence_gop_structure_intra_only;
    heif_track *t = NULL;
    OK(heif_context_add_visual_sequence_track(ctx, 64, 64, heif_track_type_image_sequence, o, so, &t));
    if (!strcmp(mode, "implicit")) callback_track = t;
    heif_image *im = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &im));
    OK(heif_image_add_plane(im, heif_channel_interleaved, 64, 64, 8));
    size_t stride;
    uint8_t *rgb = heif_image_get_plane2(im, heif_channel_interleaved, &stride);
    fill(rgb, stride, 64, 64, 3);
    for (unsigned i = 0; i < 4; ++i) {
        heif_image_set_duration(im, 40 + i);
        OK(heif_track_encode_sequence_image(t, im, enc, so));
    }
    assert(submitted == 4 && emitted == 2 && !drains);
    heif_image_release(im);
    heif_track_options_release(o);
    heif_sequence_encoding_options_release(so);
    heif_error rc = heif_error_success;
    int implicit = !strcmp(mode, "implicit");
    if (!implicit) rc = heif_track_encode_end_of_sequence(t, enc);
    if (implicit) heif_encoder_release(enc);
    if (rc.code) {
        assert(heif_context_write_to_file(ctx, file).code);
    } else {
        OK(heif_context_write_to_file(ctx, file));
        if (implicit) OK(heif_context_write_to_file(ctx, file));
    }
    callback_track = NULL;
    if (!implicit) heif_encoder_release(enc);
    heif_track_release(t);
    heif_context_free(ctx);
    assert(frees == 1);
    printf("%u,%u,%u,%u,%u,%d/%d\n", starts, submitted, emitted, drains, frees, rc.code, rc.subcode);
}
static void read_back(heif_context *ctx, const char *file) {
    OK(heif_context_read_from_file(ctx, file, NULL));
    heif_track *t = heif_context_get_track(ctx, 0);
    assert(t);
    for (int i = 0; i < 4; ++i) {
        heif_image *im = NULL;
        OK(heif_track_decode_next_image(t, &im, heif_colorspace_undefined, heif_chroma_undefined, NULL));
        unsigned hash = 2166136261u;
        for (int j = 0; j < 3; ++j) {
            size_t stride;
            const uint8_t *plane = heif_image_get_plane_readonly2(im, (heif_channel)j, &stride);
            int n = j ? 32 : 64;
            assert(plane && stride >= (size_t)n);
            for (int y = 0; y < n; ++y)
                for (int x = 0; x < n; ++x) hash = (hash ^ plane[y * stride + x]) * 16777619u;
        }
        printf("%u.%08x ", heif_image_get_duration(im), hash);
        heif_image_release(im);
    }
    heif_image *im = NULL;
    assert(heif_track_decode_next_image(t, &im, heif_colorspace_undefined, heif_chroma_undefined, NULL).code == heif_error_End_of_sequence);
    heif_track_release(t);
    heif_context_free(ctx);
}
int main(int argc, char **argv) {
    assert(argc == 6);
    init(argv[1]);
    mode = argv[2];
    hevc = !strcmp(argv[3], "heic");
    heif_context *ctx = heif_context_alloc();
    if (!strcmp(mode, "read")) read_back(ctx, argv[5]);
    else {
        input = fopen(argv[4], "rb");
        assert(input);
        encode(ctx, argv[5]);
        fclose(input);
    }
    heif_deinit();
    return 0;
}
