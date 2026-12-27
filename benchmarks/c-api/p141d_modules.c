// SPDX-License-Identifier: LGPL-3.0-or-later
// Register upstream encoder DSOs alongside the built-ins. Only the identity
// and priority change, so both libraries call the same sequence callbacks.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>

static heif_encoder_plugin encoder;
static const char *name(void) { return "P14.1 external module"; }

static void *load_encoder(const char *path) {
    void *module = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!module) {
        fprintf(stderr, "%s\n", dlerror());
        exit(2);
    }
    const heif_plugin_info *info = dlsym(module, "plugin_info");
    assert(info && info->type == heif_plugin_type_encoder && info->plugin);
    const heif_encoder_plugin *table = info->plugin;
    assert(table->plugin_api_version == 4);
    encoder = *table;
    encoder.priority = 9999;
    encoder.id_name = "p141d-external";
    encoder.get_plugin_name = name;
    OK(heif_register_encoder_plugin(&encoder));
    return module;
}

static void references(const char *file, int pair) {
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, file, NULL));
    assert(heif_context_number_of_sequence_tracks(ctx) == (pair ? 4 : 2));
    for (uint32_t id = 1; id <= (pair ? 2u : 1u); ++id) {
        heif_track *color = heif_context_get_track(ctx, id);
        heif_track *alpha = heif_context_get_track(ctx, pair ? 5 - id : 2);
        assert(color && alpha);
        printf("%d\n", heif_track_has_alpha_channel(color));
        uint32_t target = 0, kind = heif_track_reference_type_auxiliary;
        assert(heif_track_get_number_of_track_reference_of_type(alpha, kind) == 1);
        assert(heif_track_get_references_from_track(alpha, kind, &target) == 1 && target == id);
        heif_track_release(alpha);
        heif_track_release(color);
    }
    heif_context_free(ctx);
}

int main(int argc, char **argv) {
    assert(argc == 6);
    init(argv[1]);
    void *module = load_encoder(argv[2]);
    const int pair = !strcmp(argv[3], "pair");
    const int video = !strcmp(argv[3], "video");
    heif_context *ctx = heif_context_alloc();
    heif_context_set_sequence_timescale(ctx, 1000);
    heif_context_set_number_of_sequence_repetitions(ctx, 2);
    heif_track_options *o = heif_track_options_alloc();
    heif_track_options_set_timescale(o, 1000);
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->save_alpha_channel = 1;
    so->gop_structure = !strcmp(argv[4], "intra") ?
        heif_sequence_gop_structure_intra_only : heif_sequence_gop_structure_unrestricted;
    heif_track *t[2] = {NULL};
    heif_encoder *enc[2] = {NULL};
    for (int k = 0; k <= pair; ++k) {
        OK(heif_context_get_encoder_for_format(ctx, encoder.compression_format, &enc[k]));
        assert(!strcmp(heif_encoder_get_name(enc[k]), name()));
        OK(heif_encoder_set_lossy_quality(enc[k], 77));
        // Leave the logging level at its module default (x265 returns -1).
        heif_track_type handler = k || video ? heif_track_type_video : heif_track_type_image_sequence;
        OK(heif_context_add_visual_sequence_track(ctx, 64, 64, handler, o, so, &t[k]));
    }
    heif_image *im = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, &im));
    OK(heif_image_add_plane(im, heif_channel_interleaved, 64, 64, 8));
    size_t stride;
    uint8_t *rgb = heif_image_get_plane2(im, heif_channel_interleaved, &stride);
    for (unsigned i = 0; i < 4; ++i) {
        // Submit the second track first, so track 3 belongs to 2 and 4 to 1.
        for (int k = pair; k >= 0; --k) {
            const int v = k || video;
            fill(rgb, stride, 64, 64, 4);
            for (int y = 0; y < 64; ++y)
                for (int x = 0; x < 64; ++x) {
                    uint8_t *p = rgb + y * stride + x * 4;
                    if (v) p[0] ^= 0xff;
                    p[3] = (uint8_t)((v ? 63 - x : x) + 2 * y + i * 16);
                }
            heif_image_set_duration(im, v ? 43 - i : 40 + i);
            if (pair && !k && !i) {
                // An active encoder cannot be shared. The valid retry must
                // still receive frame 0 and create only one auxiliary track.
                assert(heif_track_encode_sequence_image(t[0], im, enc[1], so).code);
            }
            OK(heif_track_encode_sequence_image(t[k], im, enc[k], so));
        }
    }
    heif_image_release(im);
    heif_track_options_release(o);
    heif_sequence_encoding_options_release(so);
    OK(heif_track_encode_end_of_sequence(t[0], enc[0]));
    if (pair) heif_encoder_release(enc[1]); // implicit drain at context write
    OK(heif_context_write_to_file(ctx, argv[5]));
    heif_encoder_release(enc[0]);
    for (int k = 0; k <= pair; ++k) heif_track_release(t[k]);
    heif_context_free(ctx);
    references(argv[5], pair);
    heif_deinit();
    dlclose(module);
    return 0;
}
