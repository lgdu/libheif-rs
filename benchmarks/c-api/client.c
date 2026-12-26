// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile and link against libheif 1.23.7 only. The caller selects a runtime
// via LD_LIBRARY_PATH. Never dlopen either implementation as a fallback.
#define _GNU_SOURCE
#include <libheif/heif.h>

#include <dlfcn.h>
#include <inttypes.h>
#include <openssl/evp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static int same_library(const char* expected)
{
    Dl_info info;
    struct stat a, b;
    return dladdr((void*)heif_decode_image, &info) && info.dli_fname &&
           stat(expected, &a) == 0 && stat(info.dli_fname, &b) == 0 &&
           a.st_dev == b.st_dev && a.st_ino == b.st_ino;
}

static int same_version(void)
{
    return strcmp(heif_get_version(), LIBHEIF_VERSION) == 0 &&
           heif_get_version_number() == LIBHEIF_NUMERIC_VERSION &&
           heif_get_version_number_major() == 1 && heif_get_version_number_minor() == 23 &&
           heif_get_version_number_maintenance() == 7;
}

// A rejected file is an observation. A bad library, invalid plane, inconsistent
// shape or internal harness error must fail the whole test, never count as one.
#define CALL(label, expression) do {                                     \
    heif_error e = (expression);                                         \
    if (!e.message) goto done;                                           \
    if (e.code != heif_error_Ok) {                                       \
        if (!*e.message) goto done;                                      \
        printf("%s,%d,%d\n", label, (int)e.code, (int)e.subcode);        \
        rc = 0;                                                          \
        goto done;                                                       \
    }                                                                    \
} while (0)

static int check(unsigned char* data, size_t size, int copy)
{
    int rc = 2;
    heif_context* ctx = heif_context_alloc();
    heif_image_handle* h = NULL;
    heif_image* image = NULL;
    EVP_MD_CTX* md = EVP_MD_CTX_new();
    if (!ctx || !md) goto done;

    heif_context_set_max_decoding_threads(ctx, 0);
    if (copy) {
        CALL("read", heif_context_read_from_memory(ctx, data, size, NULL));
        // Overwrite while still allocated to catch accidental borrowing.
        memset(data, 0xcc, size);
    } else {
        CALL("read", heif_context_read_from_memory_without_copy(ctx, data, size, NULL));
    }
    heif_item_id id = 0;
    CALL("id", heif_context_get_primary_image_ID(ctx, &id));
    CALL("handle", heif_context_get_primary_image_handle(ctx, &h));
    if (!h) goto done;
    heif_context_free(ctx);
    ctx = NULL;

    if (!heif_image_handle_is_primary_image(h) || heif_image_handle_get_item_id(h) != id) goto done;
    const int hw = heif_image_handle_get_width(h);
    const int iw = heif_image_handle_get_ispe_width(h);
    const int ih = heif_image_handle_get_ispe_height(h);
    const int chroma_depth = heif_image_handle_get_chroma_bits_per_pixel(h);
    const int premul = !!heif_image_handle_is_premultiplied_alpha(h);
    const int hgt = heif_image_handle_get_height(h);
    const int depth = heif_image_handle_get_luma_bits_per_pixel(h);
    const int alpha = !!heif_image_handle_has_alpha_channel(h);
    const heif_chroma chroma = alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB;
    CALL("decode", heif_decode_image(h, &image, heif_colorspace_RGB, chroma, NULL));
    if (!image) goto done;
    heif_image_handle_release(h);
    h = NULL;

    const heif_channel plane = heif_channel_interleaved;
    int stride = 0;
    const uint8_t* pixels = heif_image_get_plane_readonly(image, plane, &stride);
    const int w = heif_image_get_width(image, plane);
    const int height = heif_image_get_height(image, plane);
    size_t stride2 = 0;
    if (w <= 0 || height <= 0 || !pixels || stride <= 0 ||
        heif_image_get_plane_readonly2(image, plane, &stride2) != pixels ||
        stride2 != (size_t)stride || !heif_image_has_channel(image, plane) ||
        heif_image_get_bits_per_pixel(image, plane) != 8 * (3 + alpha) ||
        heif_image_get_bits_per_pixel_range(image, plane) != 8 ||
        heif_image_get_primary_width(image) != w || heif_image_get_primary_height(image) != height ||
        heif_image_get_colorspace(image) != heif_colorspace_RGB ||
        heif_image_get_chroma_format(image) != chroma) goto done;
    // Row padding and alignment are internal to each implementation.
    const size_t row = (size_t)w * (3 + alpha);
    if (row > (size_t)stride || EVP_DigestInit_ex(md, EVP_sha256(), NULL) != 1) goto done;
    for (int y = 0; y < height; ++y) {
        if (EVP_DigestUpdate(md, pixels + (size_t)y * stride, row) != 1) goto done;
    }
    uint8_t digest[EVP_MAX_MD_SIZE];
    unsigned int n = 0;
    if (EVP_DigestFinal_ex(md, digest, &n) != 1 || n != 32) goto done;
    printf("ok,%" PRIu32 ",%dx%d,%dx%d,%d,%d,%d,%d,%dx%d,%d,",
           id, hw, hgt, iw, ih, depth, chroma_depth, alpha, premul,
           w, height, !!heif_image_is_premultiplied_alpha(image));
    for (unsigned i = 0; i < n; ++i) printf("%02x", digest[i]);
    putchar('\n');
    rc = 0;
done:
    EVP_MD_CTX_free(md);
    if (image) heif_image_release(image);
    if (h) heif_image_handle_release(h);
    if (ctx) heif_context_free(ctx);
    return rc;
}

int main(int argc, char** argv)
{
    if (argc != 4 || !same_library(argv[1]) || !same_version() ||
        (strcmp(argv[3], "copy") && strcmp(argv[3], "borrow"))) {
        fprintf(stderr, "Check library identity/version or usage: client LIBRARY FILE copy|borrow\n");
        return 2;
    }
    FILE* f = fopen(argv[2], "rb");
    if (!f || fseek(f, 0, SEEK_END)) return 2;
    const long len = ftell(f);
    if (len < 1 || len > 33554432 || fseek(f, 0, SEEK_SET)) return 2;
    unsigned char* input = malloc((size_t)len);
    if (!input || fread(input, 1, (size_t)len, f) != (size_t)len) return 2;
    fclose(f);
    const heif_error init = heif_init(NULL);
    if (init.code != heif_error_Ok) return 2;
    if (heif_error_success.code != heif_error_Ok ||
        heif_error_success.subcode != heif_suberror_Unspecified || !heif_error_success.message ||
        !heif_have_decoder_for_format(heif_compression_HEVC) ||
        !heif_have_decoder_for_format(heif_compression_AV1)) return 2;
    const int rc = check(input, (size_t)len, !strcmp(argv[3], "copy"));
    heif_deinit();
    free(input);
    return rc;
}
