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

int main(int argc, char **argv)
{
    if (argc != 2) return 2;
    int status = 1;
    avifRGBImage rgba = {0}, map = {0}, hdr = {0};
    avifImage *scaled = NULL;
    avifDecoder *decoder = avifDecoderCreate();
    REQUIRE(decoder);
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
    hdr.format = AVIF_RGB_FORMAT_RGB;
    hdr.depth = 16;
    CALL(avifImageApplyGainMap(base, gm, 1.0f, AVIF_COLOR_PRIMARIES_BT2020,
                               AVIF_TRANSFER_CHARACTERISTICS_LINEAR, &hdr, NULL, &decoder->diag));
    REQUIRE(hdr.width == base->width && hdr.height == base->height);

    // A single ASCII header line, then native-endian RGBA10 and two RGB8
    // renditions of the unscaled gain, native linear RGB16 and the RGB8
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
    REQUIRE(emit(&map, 3) && emit(&hdr, 6));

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
