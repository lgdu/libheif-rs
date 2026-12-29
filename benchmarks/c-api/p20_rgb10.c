// SPDX-License-Identifier: LGPL-3.0-or-later
// Read the stored 10-bit identity planes with the strict libavif decoder.
#include <avif/avif.h>
#include <stdint.h>
#include <stdio.h>

#define CALL(expr) do { avifResult r = (expr); if (r != AVIF_RESULT_OK) { \
    fprintf(stderr, "%s %s\n", avifResultToString(r), d->diag.error); goto done; }} while (0)

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    avifDecoder *d = avifDecoderCreate();
    if (!d) return 1;
    int status = 1;
    d->strictFlags = AVIF_STRICT_ENABLED;
    d->imageContentToDecode = AVIF_IMAGE_CONTENT_ALL;
    d->maxThreads = 1;
    CALL(avifDecoderSetIOFile(d, argv[1]));
    CALL(avifDecoderParse(d));
    CALL(avifDecoderNextImage(d));
    const avifImage *base = d->image;
    const avifImage *map = base->gainMap ? base->gainMap->image : NULL;
    if (!map || map->depth != 10 || map->yuvFormat != AVIF_PIXEL_FORMAT_YUV444 ||
        map->yuvRange != AVIF_RANGE_FULL || map->matrixCoefficients != AVIF_MATRIX_COEFFICIENTS_IDENTITY)
        goto done;
    printf("%u %u %u %d %u %u %d\n", base->width, base->height, base->depth, !!base->alphaPlane,
           map->width, map->height, base->transformFlags & AVIF_TRANSFORM_IROT ? base->irot.angle : 0);
    // RGB uses the R, G and B planes in that order, ignoring row padding.
    for (unsigned k = 0; k < 3; ++k) {
        const unsigned c = (k + 2) % 3;
        const uint32_t stride = map->yuvRowBytes[c];
        if (!map->yuvPlanes[c] || stride < map->width * 2u) goto done;
        for (unsigned y = 0; y < map->height; ++y)
            if (fwrite(map->yuvPlanes[c] + (size_t)y * stride, 2, map->width, stdout) != map->width)
                goto done;
    }
    status = 0;
done:
    avifDecoderDestroy(d);
    return status;
}
