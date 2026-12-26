// SPDX-License-Identifier: LGPL-3.0-or-later
// Use the same pinned colour fixtures and mutations as the decoding options probe.
#define main options_main
#include "options.c"
#undef main

static void record(heif_image *img, const char *name, int pass) {
    int total = heif_image_get_decoding_warnings(img, 0, NULL, 0);
    assert(total >= 0 && total < 32);
    assert(heif_image_get_decoding_warnings(img, 10, NULL, 0) == total);
    heif_error all[32];
    assert(heif_image_get_decoding_warnings(img, 0, all, 32) == total);
    assert(heif_image_get_decoding_warnings(img, total, all, 1) == 0);
    assert(heif_image_get_decoding_warnings(img, total + 2, all, 1) == 0);
    printf("%s,%s,%d,%d,", fixture, name, pass, total);
    uint64_t text = UINT64_C(14695981039346656037);
    for (int i = 0; i < total; ++i) {
        heif_error e[2] = {heif_error_success, heif_error_success};
        int n = heif_image_get_decoding_warnings(img, i, e, 2);
        assert(n == (total - i > 1 ? 2 : 1));
        for (int j = 0; j < n; ++j)
            assert(e[j].code == all[i+j].code && e[j].subcode == all[i+j].subcode);
        assert(heif_image_get_decoding_warnings(img, i, e, 1) == 1 && e[0].message);
        for (const unsigned char *p = (const unsigned char*)e[0].message; *p; ++p)
            text = (text ^ *p) * UINT64_C(1099511628211);
        printf("%s%d/%d", i ? " " : "", e[0].code, e[0].subcode);
        if (getenv("HEIF_TRACE_WARNINGS")) fprintf(stderr,"%s %s %d %s\n",fixture,name,i,e[0].message);
    }
    printf(",%016" PRIx64 "\n", text);
}

static void probe(const char *name) {
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    read_sample(ctx, name);
    heif_image_handle *h[2] = {NULL, NULL};
    for (int i = 0; i < 2; i++) assert(!heif_context_get_primary_image_handle(ctx, &h[i]).code);
    heif_context_free(ctx);
    heif_decoding_options *opts = heif_decoding_options_alloc();
    assert(opts);
    heif_image *images[2] = {NULL, NULL};
    for (int i = 0; i < 2; i++) {
        opts->autocorrect_broken_input = (uint8_t)i;
        assert(!heif_decode_image(h[i], &images[i],
            i ? heif_colorspace_RGB : heif_colorspace_undefined,
            i ? heif_chroma_interleaved_RGBA : heif_chroma_undefined, opts).code);
        heif_image_handle_release(h[i]);
    }
    heif_decoding_options_free(opts);
    for (int i = 0; i < 2; ++i) record(images[i], name, i);
    if (!strcmp(name, "clean")) {
        // The plugin API copies code/subcode. It must not retain the supplied pointer.
        char temp[] = "temporary";
        heif_error e = {heif_error_Invalid_input, heif_suberror_Unknown_NCLX_matrix_coefficients, temp};
        heif_image_add_decoding_warning(images[0], e);
        memset(temp, 0, sizeof(temp));
        heif_image_add_decoding_warning(images[0], (heif_error){heif_error_Canceled, heif_suberror_Unspecified, NULL});
        heif_image_add_decoding_warning(images[0], e);
        record(images[0], "plugin", 0);
        record(images[1], "isolated", 0);
    }
    heif_image_release(images[0]);
    heif_image_release(images[1]);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    Dl_info info;
    struct stat a, b;
    assert(dladdr((void*)heif_image_get_decoding_warnings, &info) && info.dli_fname);
    assert(!stat(info.dli_fname, &a) && !stat(argv[1], &b));
    assert(a.st_dev == b.st_dev && a.st_ino == b.st_ino);
    assert(!heif_init(NULL).code);
    for (int i = 2; i <= 3; ++i) {
        fixture = i == 2 ? "heic" : "avif";
        input = argv[i];
        probe("clean");
        probe("range_conflict");
        probe("colr_primaries");
        if (i == 2) probe("vui_reserved");
    }
    heif_deinit();
    return 0;
}
