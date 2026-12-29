// SPDX-License-Identifier: LGPL-3.0-or-later
#include <avif/avif.h>
#include <stdio.h>

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    avifDecoder *decoder = avifDecoderCreate();
    if (!decoder) return 1;
    avifResult r = avifDecoderSetIOFile(decoder, argv[1]);
    if (r == AVIF_RESULT_OK) r = avifDecoderParse(decoder);
    if (r == AVIF_RESULT_OK) r = avifDecoderNextImage(decoder);
    const avifImage *image = decoder->image;
    if (r == AVIF_RESULT_OK)
        printf("%ux%u,%u,%d,%d\n", image->width, image->height, image->depth,
               !!image->alphaPlane, image->alphaPremultiplied);
    else printf("%s: %s\n", avifResultToString(r), decoder->diag.error);
    avifDecoderDestroy(decoder);
    return 0;
}
