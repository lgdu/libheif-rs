// SPDX-License-Identifier: LGPL-3.0-or-later
// Use each warning message while it is current. The reference uses a single
// error buffer per image, so an earlier entry can be overwritten by the next.
#include "../author.h"
#include <inttypes.h>

static void log_error(heif_error err) {
    assert(err.message && *err.message);
    printf("%d/%d\t%s\n", err.code, err.subcode, err.message);
}
static void add(heif_image *image, int code, int detail) {
    char borrowed[] = "caller buffer";
    heif_image_add_decoding_warning(image, (heif_error){code, detail, borrowed});
    memset(borrowed, 0, sizeof borrowed);
}

static void catalogue(void) {
    heif_color_profile_nclx *p = heif_nclx_color_profile_alloc();
    assert(p);
    log_error(heif_nclx_color_profile_set_color_primaries(p, 3));
    log_error(heif_nclx_color_profile_set_transfer_characteristics(p, 3));
    log_error(heif_nclx_color_profile_set_matrix_coefficients(p, 3));
    heif_nclx_color_profile_free(p);
    heif_image *image = NULL;
    OK(heif_image_create(1, 1, heif_colorspace_monochrome, heif_chroma_monochrome, &image));
    int code, detail, index = 0;
    while (scanf("%d%d", &code, &detail) == 2) {
        add(image, code, detail);
        heif_error e;
        assert(heif_image_get_decoding_warnings(image, index++, &e, 1) == 1);
        assert((int)e.code == code && (int)e.subcode == detail);
        log_error(e);
    }
    assert(feof(stdin) && heif_image_get_decoding_warnings(image, 0, NULL, 0) == index);
    heif_image_release(image);
}

static void pages(heif_image *image, int pass) {
    enum { CAP = 32 };
    int n = heif_image_get_decoding_warnings(image, 0, NULL, 0);
    assert(n >= 0 && n < CAP && heif_image_get_decoding_warnings(image, n + 1, NULL, 0) == n);
    heif_error e[CAP];
    assert(heif_image_get_decoding_warnings(image, 0, e, CAP) == n);
    printf("list\t%d\t%d\n", pass, n);
    for (int i = 0; i <= n + 1; ++i) {
        for (int length = 1; length <= n + 1; ++length) {
            heif_error page[CAP + 1] = {0};
            int expected = i >= n ? 0 : n - i > length ? length : n - i;
            int actual = heif_image_get_decoding_warnings(image, i, page, length);
            assert(actual == expected && page[actual].message == NULL);
            for (int j = 0; j < actual; ++j) {
                assert(e[i + j].code == page[j].code && e[i + j].subcode == page[j].subcode);
            }
            if (length == 1 && actual == 1) log_error(page[0]);
        }
    }
}

static void layered(const char *input, int mask, int rgb, int corrected) {
    FILE *f = fopen(input, "rb");
    uint8_t data[4096];
    assert(f);
    size_t n = fread(data, 1, sizeof data, f);
    assert(n && feof(f) && !ferror(f));
    fclose(f);
    int sps = 0, colr = 0;
    int av1 = strstr(input, ".avif") != NULL;
    for (size_t i = 0; i + 15 <= n; ++i) {
        // As in options.c, all three VUI fields are shifted left one bit.
        if (!av1 && !memcmp(data + i, "\x02\x1a\x0c", 3)) {
            for (int j = 0; j < 3; ++j)
                if (mask & (1 << j)) data[i + j] = 6;
            ++sps;
        }
        // The AV1 sequence OBU carries 1/13/6 starting at bit 3.
        if (av1 && !memcmp(data + i, "\x20\x21\xa0\xd0", 4)) {
            for (int j = 0; j < 3; ++j) {
                if (mask & (1 << j)) {
                    data[i + j] &= 0xe0;
                    data[i + j + 1] = (data[i + j + 1] & 0x1f) | (3 << 5);
                }
            }
            ++sps;
        }
        if (!memcmp(data + i, "colrnclx", 8)) {
            data[i + 14] = 0;
            ++colr;
        }
    }
    assert(sps == 1 && colr == 1);
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_memory(ctx, data, n, NULL));
    heif_image_handle *h[2] = {0};
    for (int i = 0; i < 2; ++i) OK(heif_context_get_primary_image_handle(ctx, &h[i]));
    heif_context_free(ctx);
    heif_decoding_options *opts = heif_decoding_options_alloc();
    assert(opts);
    heif_image *out[4] = {0};
    for (int i = 0; i < 4; ++i) {
        opts->strict_decoding = i == 1 || i == 2;
        opts->autocorrect_broken_input = corrected;
        heif_error status = heif_decode_image(h[i % 2], &out[i],
            rgb ? heif_colorspace_RGB : heif_colorspace_undefined,
            rgb ? heif_chroma_interleaved_RGBA : heif_chroma_undefined, opts);
        printf("status\t%d\t", i);
        log_error(status);
        assert((status.code == 0) == (out[i] != NULL));
        if (status.code) continue;
        if (!i) {
            add(out[i], 2, 128);
            add(out[i], 7, 100);
            add(out[i], 2, 128);
        }
        pages(out[i], i);
    }
    heif_decoding_options_free(opts);
    for (int i = 0; i < 2; ++i) heif_image_handle_release(h[i]);
    for (int i = 3; i >= 0; --i) {
        if (!out[i]) continue;
        pages(out[i], 10 + i);
        heif_image_release(out[i]);
    }
}

int main(int argc, char **argv) {
    assert(argc == 3 || argc == 6);
    init(argv[1]);
    if (argc == 3) catalogue();
    else layered(argv[2], atoi(argv[3]), atoi(argv[4]), atoi(argv[5]));
    heif_deinit();
}
