// SPDX-License-Identifier: LGPL-3.0-or-later
// Select a primary or track explicitly. Emit the first native YUV frame,
// or emit the entire sequence with native integer presentation times.
#include <avif/avif.h>
#include <stdint.h>
#include <inttypes.h>
#include <stdio.h>
#include <string.h>

static int emit(const avifImage *im, int frames) {
    if (!im || (im->depth != 8 && im->depth != 10 && im->depth != 12) ||
        !im->width || !im->height || (uint64_t)im->width * im->height > 142606336)
        return 0;
    const int chroma = im->yuvFormat == AVIF_PIXEL_FORMAT_YUV420 ? 1 :
                       im->yuvFormat == AVIF_PIXEL_FORMAT_YUV422 ? 2 :
                       im->yuvFormat == AVIF_PIXEL_FORMAT_YUV444 ? 3 : 0;
    if (!chroma || (frames && (chroma != 1 || im->alphaPlane))) return 0;
    if (printf("%u %u %u %d", im->width, im->height, im->depth, chroma) < 0) return 0;
    if (frames) {
        if (printf(" %d\n", frames) < 0) return 0;
    } else if (printf(" %u 0\n", im->alphaPlane ? im->depth : 0) < 0) return 0;
    for (int c = 0; c < (im->alphaPlane ? 4 : 3); ++c) {
        const size_t row = avifImagePlaneWidth(im, c) * (im->depth == 8 ? 1u : 2u);
        const uint32_t height = avifImagePlaneHeight(im, c);
        const uint8_t *plane = avifImagePlane(im, c);
        const uint32_t stride = avifImagePlaneRowBytes(im, c);
        if (!plane || !row || !height || stride < row) return 0;
        for (uint32_t y = 0; y < height; ++y) {
            if (fwrite(plane + (size_t)y * stride, 1, row, stdout) != row) return 0;
        }
    }
    return fflush(stdout) == 0;
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    const int all = !strcmp(argv[1], "sequence");
    avifDecoderSource source;
    if (!strcmp(argv[1], "primary")) source = AVIF_DECODER_SOURCE_PRIMARY_ITEM;
    else if (all || !strcmp(argv[1], "track")) source = AVIF_DECODER_SOURCE_TRACKS;
    else return 2;
    avifDecoder *dec = avifDecoderCreate();
    if (!dec) return 2;
    int status = 2;
    dec->codecChoice = AVIF_CODEC_CHOICE_DAV1D;
    dec->maxThreads = 1;
    avifResult result = avifDecoderSetSource(dec, source);
    if (result == AVIF_RESULT_OK) result = avifDecoderSetIOFile(dec, argv[2]);
    if (result == AVIF_RESULT_OK) result = avifDecoderParse(dec);
    if (result == AVIF_RESULT_OK) {
        const int count = dec->imageCount;
        if (count < 1 || count > 100) goto finish;
        if (all && printf("%d %" PRIu64 " %" PRIu64 " %d\n", count, dec->timescale,
                          dec->durationInTimescales, dec->repetitionCount) < 0) goto finish;
        for (int i = 0; i < count; ++i) {
            result = avifDecoderNextImage(dec);
            if (result != AVIF_RESULT_OK) break;
            if (all) {
                const avifImageTiming *t = &dec->imageTiming;
                if (dec->imageIndex != i || t->timescale != dec->timescale ||
                    printf("%" PRIu64 " %" PRIu64 " ", t->ptsInTimescales,
                           t->durationInTimescales) < 0 || !emit(dec->image, 0)) goto finish;
            } else if (!i && !emit(dec->image, count)) goto finish;
        }
        if (all && result == AVIF_RESULT_OK &&
            avifDecoderNextImage(dec) != AVIF_RESULT_NO_IMAGES_REMAINING) goto finish;
    }
    if (result == AVIF_RESULT_OK) status = 0;
    else {
        fprintf(stderr, "%s: %s\n", avifResultToString(result), dec->diag.error);
        if (all && result == AVIF_RESULT_DECODE_ALPHA_FAILED) status = 3;
        if (result == AVIF_RESULT_BMFF_PARSE_FAILED || result == AVIF_RESULT_MISSING_IMAGE_ITEM)
            status = 1;
    }
finish:
    avifDecoderDestroy(dec);
    return status;
}
