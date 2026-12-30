// SPDX-License-Identifier: LGPL-3.0-or-later
// A single binary is used with both libheif providers.
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>

int main(int argc, char **argv) {
    assert(argc == 2 || argc == 3);
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    struct heif_error e = heif_context_read_from_file(ctx, argv[1], NULL);
    if (e.code) {
        printf("read %d/%d\n", e.code, e.subcode);
        heif_context_free(ctx);
        return 0;
    }
    if (argc == 3) {
        const uint32_t id = (uint32_t)strtoul(argv[2], NULL, 10);
        heif_track *track = heif_context_get_track(ctx, id);
        assert(track);
        const int mask = heif_track_get_number_of_track_reference_of_type(
            track, heif_track_reference_type_auxiliary) != 0;
        heif_decoding_options *options = heif_decoding_options_alloc();
        options->ignore_sequence_editlist = 1;
        for (size_t j = 0; j < 20; ++j) {
            heif_image *image = NULL;
            e = heif_track_decode_next_image(track, &image,
                mask ? heif_colorspace_monochrome : heif_colorspace_YCbCr,
                mask ? heif_chroma_monochrome : heif_chroma_420, options);
            if (e.code || !image) break;
            fprintf(stderr, "%u ", heif_image_get_duration(image));
            for (int channel = 0; channel < (mask ? 1 : 3); ++channel) {
                size_t stride, width = channel ? 32u : 64u;
                const uint8_t *data = heif_image_get_plane_readonly2(image, channel, &stride);
                assert(data && stride >= width);
                assert(heif_image_get_height(image, channel) == (int)width);
                for (size_t k = 0; k < width; ++k)
                    assert(fwrite(data + k * stride, 1, width, stdout) == width);
            }
            heif_image_release(image);
        }
        fprintf(stderr, "end=%d/%d\n", e.code, e.subcode);
        heif_decoding_options_free(options);
        heif_track_release(track);
        heif_context_free(ctx);
        return 0;
    }
    const size_t n = heif_context_number_of_sequence_tracks(ctx);
    assert(n == 3);
    uint32_t ids[3];
    heif_context_get_track_ids(ctx, ids);
    printf("movie %u %llu\n", heif_context_get_sequence_timescale(ctx),
           (unsigned long long)heif_context_get_sequence_duration(ctx));
    const uint32_t aux = heif_track_reference_type_auxiliary;
    for (size_t i = 0; i < n; ++i) {
        heif_track *track = heif_context_get_track(ctx, ids[i]);
        assert(track);
        printf("track %u %u", ids[i], heif_track_get_timescale(track));
        size_t count = heif_track_get_number_of_track_reference_of_type(track, aux);
        assert(count <= 1);
        if (count) {
            uint32_t to = 0;
            assert(heif_track_get_references_from_track(track, aux, &to) == count);
            assert(to != ids[i]);
            printf(" to=%u", to);
        }
        for (size_t cap = 0; cap <= 3; ++cap) {
            uint32_t from[4] = {0};
            size_t found = heif_track_find_referring_tracks(track, aux, from, cap);
            assert(found <= cap && !from[cap]);
            printf(" %zu:", found);
            for (size_t j = 0; j < found; ++j) printf("%u,", from[j]);
        }
        putchar('\n');
        unsigned frames = 0;
        while (frames < 20) {
            heif_raw_sequence_sample *s = NULL;
            e = heif_track_get_next_raw_sequence_sample(track, &s);
            if (e.code || !s) break;
            size_t size = 0;
            const uint8_t *bytes = heif_raw_sequence_sample_get_data(s, &size);
            uint64_t hash = UINT64_C(14695981039346656037);
            for (size_t j = 0; j < size; ++j)
                hash = (hash ^ bytes[j]) * UINT64_C(1099511628211);
            printf("packet %u %zu %016llx\n", heif_raw_sequence_sample_get_duration(s),
                   size, (unsigned long long)hash);
            heif_raw_sequence_sample_release(s);
            ++frames;
        }
        printf("end %d/%d %u\n", e.code, e.subcode, frames);
        heif_track_release(track);
    }
    heif_context_free(ctx);
    return 0;
}
