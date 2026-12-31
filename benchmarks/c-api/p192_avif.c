// SPDX-License-Identifier: LGPL-3.0-or-later
#include <avif/avif.h>
#include <stdio.h>
#include <string.h>

// Emit the same visible-plane records as the libheif client. The fourth
// channel is heif_channel_Alpha (6) and AVIF_CHAN_A (3), respectively.
static int dump(const avifImage *image) {
    printf("%u,%u,%d,%d\n", image->width, image->height, !!image->alphaPlane, image->alphaPremultiplied);
    for (int c = AVIF_CHAN_Y; c <= AVIF_CHAN_A; ++c) {
        const uint8_t *plane = avifImagePlane(image, c);
        if (c == AVIF_CHAN_A && !image->alphaPlane) continue;
        if (!plane) return 1;
        uint32_t width = avifImagePlaneWidth(image, c);
        uint32_t height = avifImagePlaneHeight(image, c);
        size_t stride = avifImagePlaneRowBytes(image, c);
        size_t n = (size_t)width * (image->depth > 8 ? 2 : 1);
        if (!n || !height || stride < n) return 1;
        printf("%d,%u,%u,%u\n", c == AVIF_CHAN_A ? 6 : c, width, height, image->depth);
        for (uint32_t y = 0; y < height; ++y)
            if (fwrite(plane + y * stride, 1, n, stdout) != n) return 1;
    }
    return 0;
}

int main(int argc, char **argv) {
    int pixels = argc == 3 && strcmp(argv[2], "--pixels") == 0;
    if (argc != 2 && !pixels) return 2;
    avifDecoder *decoder = avifDecoderCreate();
    if (!decoder) return 1;
    decoder->strictFlags = AVIF_STRICT_ENABLED;
    avifResult r = avifDecoderSetIOFile(decoder, argv[1]);
    if (r == AVIF_RESULT_OK) r = avifDecoderParse(decoder);
    if (r == AVIF_RESULT_OK) r = avifDecoderNextImage(decoder);
    const avifImage *image = decoder->image;
    int result = 0;
    if (pixels && r != AVIF_RESULT_OK) {
        fprintf(stderr, "%s: %s\n", avifResultToString(r), decoder->diag.error);
        result = 1;
    } else if (pixels) result = dump(image);
    else if (r == AVIF_RESULT_OK)
        printf("%ux%u,%u,%d,%d\n", image->width, image->height, image->depth,
               !!image->alphaPlane, image->alphaPremultiplied);
    else printf("%s: %s\n", avifResultToString(r), decoder->diag.error);
    avifDecoderDestroy(decoder);
    return result;
}
