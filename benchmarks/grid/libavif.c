// SPDX-License-Identifier: LGPL-3.0-or-later
// Parse and render a grid with native libavif under its default strict flags.
#include <avif/avif.h>
#include <stdio.h>
#include <string.h>

int main(int argc, char **argv)
{
    if (argc != 3) return 2;
    const int alpha = strcmp(argv[1], "rgb") != 0;
    const int prem = strcmp(argv[1], "prem") == 0;
    const int lossless = strcmp(argv[2], "lossless") == 0;
    int status = 1;
    avifDecoder *decoder = avifDecoderCreate();
    if (!decoder) return 1;
    decoder->maxThreads = 4;
    avifResult result = avifDecoderSetIOFile(decoder, "grid.heif");
    if (result == AVIF_RESULT_OK) result = avifDecoderParse(decoder);
    if (result != AVIF_RESULT_OK) goto done;
    const avifImage *image = decoder->image;
    if (decoder->alphaPresent != alpha || image->alphaPremultiplied != prem ||
        image->width != 239 || image->height != 117 || image->depth != 8) {
        fprintf(stderr, "unexpected primary geometry or alpha association\n");
        goto done;
    }
    result = avifDecoderNextImage(decoder);
    if (result != AVIF_RESULT_OK) goto done;
    image = decoder->image;
    // MIAF requires 4:2:0 grids to be even along both axes. This
    // particular canvas has odd dimensions and must use 4:4:4.
    if (image->yuvFormat != AVIF_PIXEL_FORMAT_YUV444 ||
        image->yuvRange != AVIF_RANGE_FULL || image->matrixCoefficients != (lossless ? 0 : 6) ||
        !!image->alphaPlane != alpha || image->alphaPremultiplied != prem) {
        fprintf(stderr, "unexpected decoded sampling, colour or alpha\n");
        goto done;
    }
    avifRGBImage rgb;
    avifRGBImageSetDefaults(&rgb, image);
    rgb.format = alpha ? AVIF_RGB_FORMAT_RGBA : AVIF_RGB_FORMAT_RGB;
    rgb.alphaPremultiplied = prem;
    result = avifRGBImageAllocatePixels(&rgb);
    if (result != AVIF_RESULT_OK) goto done;
    result = avifImageYUVToRGB(image, &rgb);
    if (result == AVIF_RESULT_OK) {
        const size_t row = (size_t)image->width * (alpha ? 4 : 3);
        unsigned y = 0;
        for (; y < image->height; ++y) {
            if (fwrite(rgb.pixels + y * rgb.rowBytes, 1, row, stdout) != row) break;
        }
        if (y == image->height && fflush(stdout) == 0) status = 0;
    }
    avifRGBImageFreePixels(&rgb);
done:
    if (result != AVIF_RESULT_OK) {
        fprintf(stderr, "%s %s\n", avifResultToString(result), decoder->diag.error);
    }
    avifDecoderDestroy(decoder);
    return status;
}
