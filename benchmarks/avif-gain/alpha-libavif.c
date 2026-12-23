// SPDX-License-Identifier: LGPL-3.0-or-later
// Native libavif readback of the four pinned PQ fixtures with straight alpha.
#include <avif/avif.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define REQUIRE(test) do { if (!(test)) { fprintf(stderr, "Failed check %s\n", #test); goto done; } } while (0)
#define CALL(expr) do { const avifResult r = (expr); if (r != AVIF_RESULT_OK) { \
    fprintf(stderr, "%s %s\n", avifResultToString(r), decoder->diag.error); goto done; } } while (0)
#define VALUE(f) ((double)(f).n / (f).d)

static int emit(const avifRGBImage *image, unsigned bytes_per_pixel)
{
    size_t bytes = (size_t)image->width * bytes_per_pixel;
    if (!image->pixels || image->rowBytes < bytes) return 0;
    for (size_t y = 0; y < image->height; ++y) {
        if (fwrite(image->pixels + y * image->rowBytes, 1, bytes, stdout) != bytes) return 0;
    }
    return 1;
}

// A 10-bit PQ ramp for every alpha code. Check libavif's arithmetic
// separately from the four straight-alpha files, which do not set prem.
static int check_prem(avifDecoder *decoder)
{
    int status = 1;
    const unsigned n = 1024;
    avifRGBImage rgb = {0}, hdr = {0};
    avifImage *base = avifImageCreate(n, n, 10, AVIF_PIXEL_FORMAT_YUV444);
    avifGainMap *gm = avifGainMapCreate();
    REQUIRE(base && gm);
    base->alphaPremultiplied = AVIF_TRUE;
    base->colorPrimaries = AVIF_COLOR_PRIMARIES_BT709;
    base->transferCharacteristics = AVIF_TRANSFER_CHARACTERISTICS_PQ;
    base->matrixCoefficients = AVIF_MATRIX_COEFFICIENTS_BT601;
    base->yuvRange = AVIF_RANGE_FULL;
    CALL(avifImageAllocatePlanes(base, AVIF_PLANES_ALL));
    for (unsigned a = 0; a < n; ++a) {
        for (unsigned x = 0; x < n; ++x) {
            for (int c = 0; c < 3; ++c) {
                ((uint16_t *)(base->yuvPlanes[c] + a * base->yuvRowBytes[c]))[x] = c ? 512 : x;
            }
            ((uint16_t *)(base->alphaPlane + a * base->alphaRowBytes))[x] = a;
        }
    }
    avifRGBImageSetDefaults(&rgb, base);
    CALL(avifRGBImageAllocatePixels(&rgb));
    CALL(avifImageYUVToRGB(base, &rgb));
    for (unsigned a = 0; a < n; ++a) {
        const uint16_t *row = (const uint16_t *)(rgb.pixels + a * rgb.rowBytes);
        for (unsigned x = 0; x < n; ++x) {
            unsigned v = !a ? 0 : x >= a ? 1023 : (x * 1023 + a / 2) / a;
            for (int c = 0; c < 3; ++c) REQUIRE(row[4*x+c] == v);
            REQUIRE(row[4*x+3] == a);
        }
    }
    gm->image = avifImageCreate(n, n, 8, AVIF_PIXEL_FORMAT_YUV420);
    REQUIRE(gm->image);
    gm->image->yuvRange = AVIF_RANGE_FULL;
    gm->image->matrixCoefficients = AVIF_MATRIX_COEFFICIENTS_BT601;
    CALL(avifImageAllocatePlanes(gm->image, AVIF_PLANES_YUV));
    gm->baseHdrHeadroom = (avifUnsignedFraction){1, 1};
    gm->alternateHdrHeadroom = (avifUnsignedFraction){0, 1};
    gm->useBaseColorSpace = AVIF_TRUE;
    for (int c = 0; c < 3; ++c) {
        const unsigned side = c ? n / 2 : n;
        for (unsigned y = 0; y < side; ++y) {
            memset(gm->image->yuvPlanes[c] + y * gm->image->yuvRowBytes[c], 128, side);
        }
        gm->gainMapMin[c] = gm->gainMapMax[c] = (avifSignedFraction){0, 1};
        gm->gainMapGamma[c] = (avifUnsignedFraction){1, 1};
        gm->alternateOffset[c] = (avifSignedFraction){0, 1};
    }
    hdr.format = AVIF_RGB_FORMAT_RGBA;
    hdr.depth = 16;
    for (int offset = 0; offset <= 1; ++offset) {
        for (int c = 0; c < 3; ++c) gm->baseOffset[c] = (avifSignedFraction){offset, 8};
        CALL(avifImageApplyGainMap(base, gm, 0.0f, AVIF_COLOR_PRIMARIES_BT2020,
                                   AVIF_TRANSFER_CHARACTERISTICS_LINEAR, &hdr, NULL, &decoder->diag));
        // Unassociation clears RGB at zero coverage. Tone mapping still
        // applies offsets to those pixels, even though alpha remains zero.
        const uint16_t *first = (const uint16_t *)hdr.pixels;
        for (unsigned x = 0; x < n; ++x) {
            for (int c = 0; c < 3; ++c) REQUIRE(first[4*x+c] == (offset ? 8192 : 0));
            REQUIRE(first[4*x+3] == 0);
        }
        // The single-precision intermediate differs from integer rounding
        // at exactly one 10-bit value, 820 -> 52531 instead of 52530.
        for (unsigned a = 0; a < n; ++a) {
            const uint16_t *row = (const uint16_t *)(hdr.pixels + a * hdr.rowBytes);
            REQUIRE(row[3] == (a * 65535 + 511) / 1023 + (a == 820));
        }
    }
    status = 0;
done:
    avifRGBImageFreePixels(&rgb);
    avifRGBImageFreePixels(&hdr);
    if (base) avifImageDestroy(base);
    if (gm) avifGainMapDestroy(gm);
    return status;
}

int main(int argc, char **argv)
{
    if (argc != 2) return 2;
    int status = 1;
    avifRGBImage rgba = {0}, map = {0}, hdr = {0};
    avifImage *scaled = NULL;
    avifDecoder *decoder = avifDecoderCreate();
    REQUIRE(decoder);
    if (strcmp(argv[1], "--check-prem") == 0) {
        status = check_prem(decoder);
        goto done;
    }
    decoder->codecChoice = AVIF_CODEC_CHOICE_DAV1D;
    decoder->maxThreads = 1;
    decoder->imageContentToDecode = AVIF_IMAGE_CONTENT_ALL;
    CALL(avifDecoderSetIOFile(decoder, argv[1]));
    CALL(avifDecoderParse(decoder));
    CALL(avifDecoderNextImage(decoder));
    const avifImage *base = decoder->image;
    REQUIRE(base && base->depth == 10 && base->yuvFormat == AVIF_PIXEL_FORMAT_YUV444);
    REQUIRE(base->alphaPlane && !base->alphaPremultiplied && base->yuvRange == AVIF_RANGE_FULL);
    REQUIRE(base->colorPrimaries == 2 && base->transferCharacteristics == 16 && base->matrixCoefficients == 2);
    const avifGainMap *gm = base->gainMap;
    REQUIRE(gm && gm->image && gm->useBaseColorSpace);
    const avifImage *gain = gm->image;
    REQUIRE(gain->depth == 8 && gain->yuvFormat == AVIF_PIXEL_FORMAT_YUV420 && gain->yuvRange == AVIF_RANGE_FULL);
    REQUIRE(gain->colorPrimaries == 2 && gain->transferCharacteristics == 2 && gain->matrixCoefficients == 2);

    // Preserve straight samples. Dropping alpha in YUVToRGB would blend with black.
    avifRGBImageSetDefaults(&rgba, base);
    rgba.format = AVIF_RGB_FORMAT_RGBA;
    CALL(avifRGBImageAllocatePixels(&rgba));
    CALL(avifImageYUVToRGB(base, &rgba));
    REQUIRE(rgba.depth == 10 && !rgba.alphaPremultiplied && rgba.rowBytes >= base->width * 8);
    REQUIRE(base->alphaRowBytes >= base->width * 2);
    for (size_t y = 0; y < base->height; ++y) {
        const uint8_t *src = base->alphaPlane + y * base->alphaRowBytes;
        const uint8_t *dst = rgba.pixels + y * rgba.rowBytes;
        for (size_t x = 0; x < base->width; ++x) {
            REQUIRE(memcmp(src + x * 2, dst + x * 8 + 6, 2) == 0);
        }
    }
    avifRGBImageSetDefaults(&map, gain);
    map.format = AVIF_RGB_FORMAT_RGB;
    CALL(avifRGBImageAllocatePixels(&map));
    CALL(avifImageYUVToRGB(gain, &map));
    hdr.format = AVIF_RGB_FORMAT_RGBA;
    hdr.depth = 16;
    CALL(avifImageApplyGainMap(base, gm, 1.0f, AVIF_COLOR_PRIMARIES_BT2020,
                               AVIF_TRANSFER_CHARACTERISTICS_LINEAR, &hdr, NULL, &decoder->diag));
    REQUIRE(hdr.width == base->width && hdr.height == base->height);

    // A single ASCII header line, then native-endian RGBA10 and two RGB8
    // renditions of the unscaled gain, native linear RGBA16 and the RGB8
    // gain texture after YUV scaling, for a separate sampling diagnostic.
    printf("%u %u %u %u %.17g %.17g", base->width, base->height, gain->width, gain->height,
           VALUE(gm->baseHdrHeadroom), VALUE(gm->alternateHdrHeadroom));
    for (int c = 0; c < 3; ++c) {
        printf(" %.17g %.17g %.17g %.17g %.17g", VALUE(gm->gainMapMin[c]), VALUE(gm->gainMapMax[c]),
               VALUE(gm->gainMapGamma[c]), VALUE(gm->baseOffset[c]), VALUE(gm->alternateOffset[c]));
    }
    // Like decode-rust, report the effective alternate primaries field
    // as unspecified when the gain math uses the base primaries.
    printf(" %d %d %u %u\n", gm->useBaseColorSpace, AVIF_COLOR_PRIMARIES_UNSPECIFIED,
           (unsigned)base->transferCharacteristics, base->depth);
    REQUIRE(emit(&rgba, 8) && emit(&map, 3));
    // Extra diagnostic for the nearest-neighbour path used by libheif.
    // This changes only our temporary output buffer, never the tone map.
    map.chromaUpsampling = AVIF_CHROMA_UPSAMPLING_NEAREST;
    CALL(avifImageYUVToRGB(gain, &map));
    REQUIRE(emit(&map, 3) && emit(&hdr, 8));

    // Isolate interpolation from the transfer function. libavif scales
    // YUV planes before converting the gain to RGB, see src/gainmap.c.
    scaled = avifImageCreateEmpty();
    REQUIRE(scaled);
    const avifCropRect rect = {0, 0, gain->width, gain->height};
    CALL(avifImageSetViewRect(scaled, gain, &rect));
    CALL(avifImageScale(scaled, base->width, base->height, &decoder->diag));
    avifRGBImageFreePixels(&map);
    avifRGBImageSetDefaults(&map, scaled);
    map.format = AVIF_RGB_FORMAT_RGB;
    CALL(avifRGBImageAllocatePixels(&map));
    CALL(avifImageYUVToRGB(scaled, &map));
    REQUIRE(emit(&map, 3) && fflush(stdout) == 0);
    status = 0;
done:
    avifRGBImageFreePixels(&hdr);
    avifRGBImageFreePixels(&map);
    avifRGBImageFreePixels(&rgba);
    if (scaled) avifImageDestroy(scaled);
    if (decoder) avifDecoderDestroy(decoder);
    return status;
}
