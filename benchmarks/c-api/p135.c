// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile twice against unmodified libheif 1.23.7 headers (C11, C++17).
#include "author.h"
#include <libheif/heif_components.h>
#include <libheif/heif_sequences.h>
#ifdef __cplusplus
#include <libheif/heif_cxx.h>
#endif
#define RC(name, call)                                                                                       \
    do {                                                                                                     \
        heif_error e_ = (call);                                                                              \
        printf("%s %d/%d\n", name, e_.code, e_.subcode);                                                     \
    } while (0)
#include "p135_components.h"

#include "p135_properties.h"

static heif_image *sized_picture(int alpha, int i, int width) {
    heif_image *img = NULL;
    OK(heif_image_create(width, 64, heif_colorspace_RGB,
                         alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB, &img));
    OK(heif_image_add_plane(img, heif_channel_interleaved, width, 64, 8));
    size_t stride;
    uint8_t *p = heif_image_get_plane2(img, heif_channel_interleaved, &stride);
    fill(p, stride, width, 64, 3 + alpha);
    for (int y = 0; y < 64; y++)
        for (int x = 0; x < width; x++)
            p[y * stride + (3 + alpha) * x] = (uint8_t)(85 * i);
    heif_image_set_duration(img, 40 + i);
    return img;
}

static heif_image *picture(int alpha, int i) {
    return sized_picture(alpha, i, 64);
}

#include "p135_sequences.h"
static void store_file(const char *path, int mode, int avif) {
    heif_context *c = heif_context_alloc();
    heif_encoder *enc = NULL;
    if (mode == 1)
        heif_context_get_security_limits(c)->max_children_per_box = 256;
    OK(heif_context_get_encoder_for_format(c, avif ? heif_compression_AV1 : heif_compression_HEVC, &enc));
    heif_track *tracks[3] = {NULL, NULL, NULL};
    if (mode >= 4)
        open_tracks(c, mode, tracks);
    heif_image *img = picture(0, 0);
    heif_image_handle *h = NULL;
    OK(heif_context_encode_image(c, img, enc, NULL, &h));
    uint32_t id = heif_image_handle_get_item_id(h);
    printf("cover %u\n", id);
    if (mode >= 4)
        movie_data(c, tracks, enc, mode);
    else
        add_props(c, id, mode);
    heif_image_handle_release(h);
    heif_image_release(img);
    OK(heif_context_write_to_file(c, path));
    if (mode >= 4)
        author_state(c, "saved");
    heif_encoder_release(enc);
    heif_context_free(c);
}

static void load_file(const char *path, int mode) {
    heif_context *c = NULL;
    heif_image_handle *h = NULL;
#ifdef __cplusplus
    heif::Context owner;
    if (mode != 1) {
        const char *stage = "read";
        try {
            owner.read_from_file(path);
            stage = "primary";
            auto cover = owner.get_primary_image_handle();
            c = heif_image_handle_get_context(cover.get_raw_image_handle());
            assert(c);
            if (mode >= 0)
                assert(cover.get_width() > 0 && cover.get_height() > 0);
        } catch (const heif::Error &err) {
            printf("%s %d/%d\n", stage, err.get_code(), err.get_subcode());
            return;
        }
    }
#endif
    if (!c) {
        c = heif_context_alloc();
        if (mode == 1)
            heif_context_get_security_limits(c)->max_children_per_box = 256;
        heif_error e = heif_context_read_from_file(c, path, NULL);
        if (e.code) {
            printf("read %d/%d\n", e.code, e.subcode);
            heif_context_free(c);
            return;
        }
    }
    heif_error e = heif_context_get_primary_image_handle(c, &h);
    if (e.code) {
        printf("primary %d/%d\n", e.code, e.subcode);
        heif_context_free(c);
        return;
    }
    if (mode == -1) {
        describe(h);
        printf("tracks %d %d %u %llu\n", heif_context_has_sequence(c),
               heif_context_number_of_sequence_tracks(c), heif_context_get_sequence_timescale(c),
               (unsigned long long)heif_context_get_sequence_duration(c));
    } else if (mode >= 4)
        read_movie(c, mode);
    else
        read_props(c, h);
    heif_image_handle_release(h);
    heif_context_free(c);
}

int main(int argc, char **argv) {
    assert(argc >= 3);
    init(argv[1]);
    if (!strcmp(argv[2], "changes"))
        encoder_changes();
    else if (!strcmp(argv[2], "components"))
        components();
    else if (!strcmp(argv[2], "sensors"))
        sensors();
    else if (!strcmp(argv[2], "samples"))
        samples();
    else if (!strcmp(argv[2], "write"))
        store_file(argv[3], atoi(argv[4]), atoi(argv[5]));
    else if (!strcmp(argv[2], "read"))
        load_file(argv[3], atoi(argv[4]));
    else if (!strcmp(argv[2], "edges"))
        track_edges();
    else
        return 2;
    heif_deinit();
    return 0;
}
