// SPDX-License-Identifier: LGPL-3.0-or-later
// Raw packets only. Data is piped to the local comparison helper.
#include "../../c-api/author.h"
#include <libheif/heif_sequences.h>

int main(int argc, char **argv) {
    assert(argc == 4);
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    heif_error e = heif_context_read_from_file(ctx, argv[2], NULL);
    const char *stage = "read";
    if (!e.code) {
        heif_track *t = heif_context_get_track(ctx, (uint32_t)atoi(argv[3]));
        stage = "absent";
        if (t) {
            stage = "end";
            for (unsigned i = 0; i < 4096; ++i) {
                heif_raw_sequence_sample *p = NULL;
                e = heif_track_get_next_raw_sequence_sample(t, &p);
                if (e.code || !p)
                    break;
                size_t n = 0;
                const uint8_t *data = heif_raw_sequence_sample_get_data(p, &n);
                assert(n && n == heif_raw_sequence_sample_get_data_size(p));
                printf("packet 0 0 0 0 0 %u 0 0 %zu\n", heif_raw_sequence_sample_get_duration(p), n);
                assert(fwrite(data, 1, n, stdout) == n);
                heif_raw_sequence_sample_release(p);
            }
            heif_track_release(t);
        }
    }
    printf("%s %d/%d\n", stage, e.code, e.subcode);
    heif_context_free(ctx);
    heif_deinit();
}
