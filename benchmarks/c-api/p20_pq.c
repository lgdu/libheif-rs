// SPDX-License-Identifier: LGPL-3.0-or-later
// Ask libavif to apply the gain map using its integer linear BT.2020 profile.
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
    avifRGBImage hdr = {0};
    d->strictFlags = AVIF_STRICT_ENABLED;
    d->imageContentToDecode = AVIF_IMAGE_CONTENT_ALL;
    d->maxThreads = 1;
    CALL(avifDecoderSetIOFile(d, argv[1]));
    CALL(avifDecoderParse(d));
    CALL(avifDecoderNextImage(d));
    const avifImage *base = d->image;
    const avifGainMap *gm = base->gainMap;
    if (base->width != 128 || base->height != 128 || base->depth != 10 ||
        base->yuvFormat != AVIF_PIXEL_FORMAT_YUV444 || !base->alphaPlane ||
        base->transferCharacteristics != AVIF_TRANSFER_CHARACTERISTICS_PQ ||
        !gm || !gm->image || gm->image->width != 96 || gm->image->height != 64 ||
        gm->image->depth != 8 || gm->image->yuvFormat != AVIF_PIXEL_FORMAT_YUV420)
        goto done;
    printf("%d\n", base->alphaPremultiplied);
    const float stops[] = {0, 1, 3};
    for (int i = 0; i < 3; ++i) {
        hdr.format = AVIF_RGB_FORMAT_RGBA;
        hdr.depth = 16;
        CALL(avifImageApplyGainMap(base, gm, stops[i], AVIF_COLOR_PRIMARIES_BT2020,
                                  AVIF_TRANSFER_CHARACTERISTICS_LINEAR, &hdr, NULL, &d->diag));
        if (hdr.width != base->width || hdr.height != base->height ||
            hdr.rowBytes < 8 * hdr.width || hdr.alphaPremultiplied) goto done;
        for (unsigned y = 0; y < hdr.height; ++y) {
            if (fwrite(hdr.pixels + y * hdr.rowBytes, 8, hdr.width, stdout) != hdr.width) goto done;
        }
        avifRGBImageFreePixels(&hdr);
    }
    status = 0;
done:
    avifRGBImageFreePixels(&hdr);
    avifDecoderDestroy(d);
    return status;
}
