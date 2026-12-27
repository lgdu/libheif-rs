// SPDX-License-Identifier: LGPL-3.0-or-later
// Use the same binary with each library. No private headers or Rust ABI.
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc < 3) return 2;
    heif_context *ctx = heif_context_alloc();
    if (getenv("FRAME_LIMIT"))
        heif_context_get_security_limits(ctx)->max_sequence_frames = atoi(getenv("FRAME_LIMIT"));
    heif_error e = heif_context_read_from_file(ctx, argv[1], NULL);
    unsigned tracks = 0, count = 0, limit = argc >= 4 ? atoi(argv[3]) : 0;
    uint64_t ticks = 0, bytes = 0, hash = 0;
    if (e.code) goto done;
    tracks = heif_context_number_of_sequence_tracks(ctx);
    if (!tracks) goto done;
    uint32_t *ids = calloc(tracks, sizeof(uint32_t));
    heif_context_get_track_ids(ctx, ids);
    heif_track *track = heif_context_get_track(ctx, ids[0]);
    free(ids);
    if (!track) goto done;
    int first = !strcmp(argv[2], "first");
    if (first) limit = 1;
    int sintel = !strcmp(argv[2], "sintel") || !strcmp(argv[2], "mix");
    int yuv = first || sintel || !strcmp(argv[2], "yuv");
    while (limit == 0 || count < limit) {
        if (yuv && (strcmp(argv[2], "mix") || count % 3 != 1)) {
            heif_image *im = NULL;
            e = heif_track_decode_next_image(track, &im, heif_colorspace_YCbCr, heif_chroma_420, NULL);
            if (e.code || !im) break;
            ticks += heif_image_get_duration(im);
            fprintf(stderr, "%u ", heif_image_get_duration(im));
            for (int i = 0; i < 3; i++) {
                int width = ((first || sintel) ? 192 : 64) >> (i != 0);
                int height = ((first || sintel) ? 80 : 64) >> (i != 0);
                size_t stride = 0;
                const uint8_t *data = heif_image_get_plane_readonly2(im, (enum heif_channel)i, &stride);
                if (!data || heif_image_get_width(im, (enum heif_channel)i) != width ||
                    heif_image_get_height(im, (enum heif_channel)i) != height) return 3;
                for (int j = 0; j < height; j++)
                    if (fwrite(data + j * stride, 1, width, stdout) != (size_t)width) return 4;
            }
            heif_image_release(im);
        } else {
            heif_raw_sequence_sample *sample = NULL;
            e = heif_track_get_next_raw_sequence_sample(track, &sample);
            if (e.code || !sample) break;
            size_t n = 0;
            const uint8_t *data = heif_raw_sequence_sample_get_data(sample, &n);
            const uint32_t dt = heif_raw_sequence_sample_get_duration(sample);
            ticks += dt;
            bytes += n;
            hash = hash * 31 + dt;
            for (size_t i = 0; i < n; i++) hash = hash * 31 + data[i];
            heif_raw_sequence_sample_release(sample);
        }
        count++;
    }
    heif_track_release(track);
done:
    fprintf(stderr, "tracks=%u count=%u ticks=%llu bytes=%llu checksum=%llx end=%d/%d\n",
            tracks, count, (unsigned long long)ticks, (unsigned long long)bytes,
            (unsigned long long)hash, e.code, e.subcode);
    heif_context_free(ctx);
    return 0;
}
