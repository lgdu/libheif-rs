// SPDX-License-Identifier: LGPL-3.0-or-later
// Read only the synthetic AVIF outputs of gain.rs with pinned native libavif.
#include <avif/avif.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define REQUIRE(test) do { if (!(test)) { fprintf(stderr, "Failed check %s\n", #test); goto done; } } while (0)
#define CALL(expr) do { const avifResult r = (expr); if (r != AVIF_RESULT_OK) { \
    fprintf(stderr, "%s %s\n", avifResultToString(r), decoder->diag.error); goto done; } } while (0)

static int check_gain(const avifImage *map, unsigned channels)
{
    if (!map || map->depth != 8 || map->width != (channels == 1 ? 64u : 54u) ||
        map->height != (channels == 1 ? 32u : 27u) ||
        map->yuvFormat != (channels == 1 ? AVIF_PIXEL_FORMAT_YUV400 : AVIF_PIXEL_FORMAT_YUV444) ||
        (channels == 3 && map->matrixCoefficients != AVIF_MATRIX_COEFFICIENTS_IDENTITY)) return 0;
    // Lossless identity AV1 stores RGB in G,B,R plane order.
    for (unsigned c = 0; c < channels; ++c) {
        const unsigned k = channels == 1 ? 0 : (c + 2) % 3;
        if (!map->yuvPlanes[k] || map->yuvRowBytes[k] < map->width) return 0;
        for (unsigned y = 0; y < map->height; ++y) {
            const uint8_t *row = map->yuvPlanes[k] + y * map->yuvRowBytes[k];
            for (unsigned x = 0; x < map->width; ++x) {
                const unsigned i = (y * map->width + x) * channels + c;
                if (row[x] != (uint8_t)(29 * i + 31)) return 0;
            }
        }
    }
    return 1;
}

// Recover straight codes independently of avifImageYUVToRGB. This deliberately
// handles only gain.rs's identity SDR and neutral limited-range HDR ramps.
static int straighten(const avifImage *base, avifRGBImage *rgba)
{
    const int hdr = base->depth == 10;
    if (base->yuvFormat != (hdr ? AVIF_PIXEL_FORMAT_YUV420 : AVIF_PIXEL_FORMAT_YUV444) ||
        base->yuvRange != (hdr ? AVIF_RANGE_LIMITED : AVIF_RANGE_FULL) ||
        base->matrixCoefficients != (hdr ? AVIF_MATRIX_COEFFICIENTS_BT2020_NCL : AVIF_MATRIX_COEFFICIENTS_IDENTITY) ||
        !base->alphaPlane || base->alphaRowBytes < base->width * (hdr ? 2 : 1)) return 0;
    for (int k = 0; k < 3; ++k) {
        unsigned width = hdr && k ? base->width / 2 : base->width;
        if (!base->yuvPlanes[k] || base->yuvRowBytes[k] < width * (hdr ? 2 : 1)) return 0;
    }
    for (unsigned y = 0; y < base->height; ++y) {
        const uint8_t *alpha = base->alphaPlane + y * base->alphaRowBytes;
        const uint8_t *plane[3];
        for (int c = 0; c < 3; ++c) {
            plane[c] = base->yuvPlanes[c] + (hdr && c ? y / 2 : y) * base->yuvRowBytes[c];
        }
        uint8_t *dst = rgba->pixels + y * rgba->rowBytes;
        for (unsigned x = 0; x < base->width; ++x) {
            const unsigned a = (y * base->width + x) % (1u << base->depth);
            if (hdr) {
                if (((const uint16_t *)alpha)[x] != a ||
                    ((const uint16_t *)plane[1])[x/2] != 512 || ((const uint16_t *)plane[2])[x/2] != 512) return 0;
                // 4:2:0 unassociation happens before quantizing to RGB10.
                float v = (((const uint16_t *)plane[0])[x] - 64.f) / 876.f;
                if (v < 0.f || v > 1.f) return 0;
                if (base->alphaPremultiplied) v = a ? v / (a / 1023.f) : 0.f;
                uint16_t *pixel = (uint16_t *)dst + 4*x;
                pixel[0] = pixel[1] = pixel[2] = v >= 1.f ? 1023 : (uint16_t)(v * 1023.f + .5f);
                pixel[3] = (uint16_t)a;
            } else {
                if (alpha[x] != a) return 0;
                for (unsigned c = 0; c < 3; ++c) {
                    unsigned v = plane[(c+2)%3][x];
                    if (base->alphaPremultiplied) v = a ? (v*255 + a/2) / a : 0;
                    dst[4*x+c] = (uint8_t)(v > 255 ? 255 : v);
                }
                dst[4*x+3] = (uint8_t)a;
            }
        }
    }
    return 1;
}

int main(int argc, char **argv)
{
    if (argc != 6) return 2;
    const unsigned transfer = atoi(argv[2]), depth = atoi(argv[3]), channels = atoi(argv[5]);
    const int prem = atoi(argv[4]);
    const unsigned color = transfer == 13 ? 8 : 10;
    int status = 1;
    avifRGBImage straight = {0};
    avifRGBImage rendered = {.depth=16, .format=AVIF_RGB_FORMAT_RGBA};
    avifRGBImage replay = rendered, flipped = rendered;
    avifDecoder *decoder = avifDecoderCreate();
    REQUIRE(decoder);
    decoder->maxThreads = 1;
    decoder->codecChoice = AVIF_CODEC_CHOICE_DAV1D;
    decoder->imageContentToDecode = AVIF_IMAGE_CONTENT_ALL;
    CALL(avifDecoderSetIOFile(decoder, argv[1]));
    CALL(avifDecoderParse(decoder));
    avifImage *base = decoder->image;
    REQUIRE(base && decoder->alphaPresent && base->alphaPremultiplied == prem && base->gainMap);
    if (depth != color) {
        const avifResult r = avifDecoderNextImage(decoder);
        REQUIRE(r == AVIF_RESULT_DECODE_ALPHA_FAILED && strstr(decoder->diag.error, "bit depth"));
        puts("AVIF_RESULT_DECODE_ALPHA_FAILED");
        status = 0;
        goto done;
    }
    CALL(avifDecoderNextImage(decoder));
    REQUIRE(base->width == 128 && base->height == 64 && base->depth == color &&
            base->transferCharacteristics == transfer && base->alphaPremultiplied == prem);
    REQUIRE(base->gainMap && check_gain(base->gainMap->image, channels));
    avifRGBImageSetDefaults(&straight, base);
    REQUIRE(straight.format == AVIF_RGB_FORMAT_RGBA && !straight.alphaPremultiplied && straight.depth == color);
    CALL(avifRGBImageAllocatePixels(&straight));
    REQUIRE(straighten(base, &straight));

    // Compare the YUV entry point with explicit signal-domain unassociation
    // followed by the same gain-map math. Flip only the in-memory prem flag
    // as a negative control. The original encoded file is never modified.
    const avifColorPrimaries primaries = AVIF_COLOR_PRIMARIES_BT2020;
    const avifTransferCharacteristics linear = AVIF_TRANSFER_CHARACTERISTICS_LINEAR;
    CALL(avifImageApplyGainMap(base, base->gainMap, 1.f, primaries, linear, &rendered, NULL, &decoder->diag));
    CALL(avifRGBImageApplyGainMap(&straight, base->colorPrimaries, base->transferCharacteristics,
                                  base->gainMap, 1.f, primaries, linear, &replay, NULL, &decoder->diag));
    base->alphaPremultiplied = !prem;
    CALL(avifImageApplyGainMap(base, base->gainMap, 1.f, primaries, linear, &flipped, NULL, &decoder->diag));
    base->alphaPremultiplied = prem;

    const avifRGBImage *images[] = {&rendered, &replay, &flipped};
    for (int i = 0; i < 3; ++i) {
        const avifRGBImage *im = images[i];
        REQUIRE(im->pixels && im->width == base->width && im->height == base->height && im->rowBytes >= 8 * im->width);
    }
    unsigned changed = 0, rounding = 0, transparent = 0;
    const unsigned max = (1u << depth) - 1;
    for (unsigned y = 0; y < base->height; ++y) {
        const uint16_t *row = (const uint16_t *)(rendered.pixels + y * rendered.rowBytes);
        const uint16_t *other = (const uint16_t *)(flipped.pixels + y * flipped.rowBytes);
        REQUIRE(memcmp(row, replay.pixels + y * replay.rowBytes, 8 * base->width) == 0);
        for (unsigned x = 0; x < base->width; ++x) {
            const unsigned a = (y * base->width + x) & max;
            const unsigned expected = (a * 65535 + max / 2) / max;
            // libavif's float normalization rounds 10-bit code 820 up by one.
            REQUIRE(row[4*x+3] == expected + (depth == 10 && a == 820));
            REQUIRE(row[4*x+3] == other[4*x+3]);
            if (row[4*x+3] != expected) ++rounding;
            if (!a && (row[4*x] || row[4*x+1] || row[4*x+2])) ++transparent;
            if (memcmp(row + 4*x, other + 4*x, 6) != 0) {
                REQUIRE(a < max);
                if (a) ++changed;
            }
        }
    }
    REQUIRE(changed > 0);
    printf("AVIF_RESULT_OK %u %u %u\n", changed, rounding, transparent);
    status = 0;
done:
    avifRGBImageFreePixels(&straight);
    avifRGBImageFreePixels(&rendered);
    avifRGBImageFreePixels(&replay);
    avifRGBImageFreePixels(&flipped);
    if (decoder) avifDecoderDestroy(decoder);
    return status;
}
