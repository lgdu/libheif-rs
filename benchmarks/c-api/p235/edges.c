// SPDX-License-Identifier: LGPL-3.0-or-later
#include "../author.h"
#include <libheif/heif_sequences.h>

static void ids(const uint32_t *v, size_t n) {
    for (size_t i = 0; i < n; i++)
        printf("%s%u", i ? "." : "", v[i]);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, argv[2], NULL));
    uint32_t tracks[5];
    assert(heif_context_number_of_sequence_tracks(ctx) == 5);
    heif_context_get_track_ids(ctx, tracks);
    for (unsigned i = 0; i < 5; i++) {
        heif_track *t = heif_context_get_track(ctx, tracks[i]);
        assert(t && heif_track_get_id(t) == tracks[i]);
        printf("%u", tracks[i]);
        uint32_t kinds[2] = {0};
        size_t n = heif_track_get_number_of_track_reference_types(t);
        assert(n <= 2);
        if (n)
            heif_track_get_track_reference_types(t, kinds);
        printf(",");
        for (size_t j = 0; j < n; j++) {
            printf("%s%c%c%c%c=", j ? "|" : "", kinds[j] >> 24, (kinds[j] >> 16) & 255,
                   (kinds[j] >> 8) & 255, kinds[j] & 255);
            uint32_t values[4] = {0};
            size_t len = heif_track_get_number_of_track_reference_of_type(t, kinds[j]);
            assert(len && len <= 4);
            assert(len == heif_track_get_references_from_track(t, kinds[j], values));
            ids(values, len);
        }
        const uint32_t tags[] = {TAG("cdsc"), TAG("zzzz"), TAG("auxl")};
        for (size_t j = 0; j < 3; j++) {
            for (size_t cap = 0; cap <= 4; cap++) {
                uint32_t sources[5] = {0};
                size_t len = heif_track_find_referring_tracks(t, tags[j], sources, cap);
                assert(len <= cap && !sources[cap]);
                printf(",");
                ids(sources, len);
            }
        }
        puts("");
        heif_track_release(t);
    }
    heif_context_free(ctx);
    heif_deinit();
}
