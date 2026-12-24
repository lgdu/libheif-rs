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

// A fresh decoder per target ensures NthImage cannot satisfy the request
// from a cached picture or by simply advancing the preceding call.
static int nth(const char *path) {
    int count = 1;
    for (int i = 0; i < count; ++i) {
        avifDecoder *dec = avifDecoderCreate();
        if (!dec) return 2;
        dec->codecChoice = AVIF_CODEC_CHOICE_DAV1D;
        dec->maxThreads = 1;
        avifImageTiming timing;
        int ok = avifDecoderSetSource(dec, AVIF_DECODER_SOURCE_TRACKS) == AVIF_RESULT_OK &&
                 avifDecoderSetIOFile(dec, path) == AVIF_RESULT_OK &&
                 avifDecoderParse(dec) == AVIF_RESULT_OK &&
                 dec->imageCount > 0 && dec->imageCount <= 100 &&
                 (!i || count == dec->imageCount) &&
                 avifDecoderNthImageTiming(dec, i, &timing) == AVIF_RESULT_OK;
        if (ok) {
            count = dec->imageCount;
            const uint32_t nearest = avifDecoderNearestKeyframe(dec, i);
            const avifResult result = avifDecoderNthImage(dec, i);
            const int status = result == AVIF_RESULT_OK ? 0 :
                               result == AVIF_RESULT_DECODE_COLOR_FAILED ? 1 :
                               result == AVIF_RESULT_DECODE_ALPHA_FAILED ? 2 : -1;
            ok = status >= 0 &&
                 printf("%d %u %" PRIu64 " %" PRIu64 " %" PRIu64 " %d\n",
                        i, nearest, timing.timescale, timing.ptsInTimescales,
                        timing.durationInTimescales, status) > 0;
            if (ok && !status) {
                ok = dec->imageIndex == i && dec->imageTiming.timescale == timing.timescale &&
                     dec->imageTiming.ptsInTimescales == timing.ptsInTimescales &&
                     dec->imageTiming.durationInTimescales == timing.durationInTimescales &&
                     emit(dec->image, 0);
            }
        }
        avifDecoderDestroy(dec);
        if (!ok) return 2;
    }
    return fflush(stdout) == 0 ? 0 : 2;
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    if (!strcmp(argv[1], "nth")) return nth(argv[2]);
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
