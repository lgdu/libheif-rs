// SPDX-License-Identifier: LGPL-3.0-or-later
// Select a primary or track explicitly. Emit the first native YUV frame,
// then require every advertised track frame to decode before returning OK.
#include <avif/avif.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static int emit(const avifImage *im, int frames) {
    if (!im || im->yuvFormat != AVIF_PIXEL_FORMAT_YUV420 || im->alphaPlane ||
        (im->depth != 8 && im->depth != 10) || !im->width || !im->height ||
        (uint64_t)im->width * im->height > 142606336)
        return 0;
    if (printf("%u %u %u 1 %d\n", im->width, im->height, im->depth, frames) < 0)
        return 0;
    for (int c = 0; c < 3; ++c) {
        size_t row = avifImagePlaneWidth(im, c) * (im->depth == 8 ? 1u : 2u);
        uint32_t height = avifImagePlaneHeight(im, c);
        const uint8_t *plane = im->yuvPlanes[c];
        if (!plane || !row || !height || im->yuvRowBytes[c] < row) return 0;
        for (uint32_t y = 0; y < height; ++y) {
            if (fwrite(plane + (size_t)y * im->yuvRowBytes[c], 1, row, stdout) != row) return 0;
        }
    }
    return fflush(stdout) == 0;
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    avifDecoderSource source;
    if (!strcmp(argv[1], "primary")) source = AVIF_DECODER_SOURCE_PRIMARY_ITEM;
    else if (!strcmp(argv[1], "track")) source = AVIF_DECODER_SOURCE_TRACKS;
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
        for (int i = 0; i < count; ++i) {
            result = avifDecoderNextImage(dec);
            if (result != AVIF_RESULT_OK) break;
            if (!i && !emit(dec->image, count)) goto finish;
        }
    }
    if (result == AVIF_RESULT_OK) status = 0;
    else {
        fprintf(stderr, "%s: %s\n", avifResultToString(result), dec->diag.error);
        if (result == AVIF_RESULT_BMFF_PARSE_FAILED || result == AVIF_RESULT_MISSING_IMAGE_ITEM)
            status = 1;
    }
finish:
    avifDecoderDestroy(dec);
    return status;
}
