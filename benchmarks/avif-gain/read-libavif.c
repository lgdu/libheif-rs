// SPDX-License-Identifier: LGPL-3.0-or-later
// Inspect libavif's automatic gain map selection, then exercise its renderer.
#include <avif/avif.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define REQUIRE(test) do { if (!(test)) { fprintf(stderr, "Check failed for %s\n", #test); goto finish; } } while (0)
#define CHECK_API(call) do { avifResult result = (call); if (result != AVIF_RESULT_OK) { \
    fprintf(stderr, "%s %s\n", avifResultToString(result), dec->diag.error); goto finish; } } while (0)
#define EQUAL(f, num, den) ((f).d && ((int64_t)(f).n * (den) == (int64_t)(f).d * (num)))

int main(int argc, char **argv) {
    // Optional arguments describe a synthetic S case, with zero channels
    // reserved for a base-only control.
    if (argc != 2 && argc != 4) return 2;
    int transfer = argc == 4 ? atoi(argv[2]) : -1;
    int channels = argc == 4 ? atoi(argv[3]) : -1;
    int reverse = transfer != 13;
    int status = 1;
    avifRGBImage out = {0};
    avifDecoder *dec = avifDecoderCreate();
    REQUIRE(dec);
    dec->codecChoice = AVIF_CODEC_CHOICE_DAV1D;
    dec->maxThreads = 1;
    dec->imageContentToDecode = AVIF_IMAGE_CONTENT_ALL;
    CHECK_API(avifDecoderSetIOFile(dec, argv[1]));
    CHECK_API(avifDecoderParse(dec));
    CHECK_API(avifDecoderNextImage(dec));
    const avifImage *base = dec->image;
    REQUIRE(base && base->yuvPlanes[0]);
    if (argc == 4) {
        REQUIRE(base->width == 512 && base->height == 384);
        REQUIRE(base->depth == (reverse ? 10u : 8u) && base->transferCharacteristics == transfer);
    }
    const avifGainMap *gm = base->gainMap;
    if (!gm) {
        REQUIRE(channels <= 0);
        puts("base-only");
        status = 0;
        goto finish;
    }
    REQUIRE(channels != 0 && gm->image && gm->image->yuvPlanes[0]);
    const avifImage *map = gm->image;
    if (argc == 4) {
        REQUIRE(map->width == 256 && map->height == 192 && map->depth == 8);
        REQUIRE((map->yuvFormat == AVIF_PIXEL_FORMAT_YUV400) == (channels == 1));
        REQUIRE(gm->useBaseColorSpace);
        REQUIRE(EQUAL(gm->baseHdrHeadroom, reverse ? 2 : 0, 1));
        REQUIRE(EQUAL(gm->alternateHdrHeadroom, reverse ? 0 : 2, 1));
        for (int i = 0; i < 3; ++i) {
            REQUIRE(EQUAL(gm->gainMapMin[i], 0, 1) && EQUAL(gm->gainMapMax[i], 2, 1));
            REQUIRE(EQUAL(gm->gainMapGamma[i], 1, 1));
            REQUIRE(EQUAL(gm->baseOffset[i], 1, 64) && EQUAL(gm->alternateOffset[i], 1, 64));
        }
    }
    out.depth = 16;
    out.format = AVIF_RGB_FORMAT_RGB;
    avifResult result = avifImageApplyGainMap(base, gm, 1.0f, AVIF_COLOR_PRIMARIES_BT2020,
                                              AVIF_TRANSFER_CHARACTERISTICS_LINEAR, &out, NULL, &dec->diag);
    if (argc == 2 && result == AVIF_RESULT_NOT_IMPLEMENTED && base->icc.size) {
        puts("map-without-icc-render");
        status = 0;
        goto finish;
    }
    REQUIRE(result == AVIF_RESULT_OK);
    REQUIRE(out.pixels && out.width == base->width && out.height == base->height && out.rowBytes >= base->width * 6);
    puts("rendered");
    status = 0;
finish:
    avifRGBImageFreePixels(&out);
    avifDecoderDestroy(dec);
    return status;
}
