// SPDX-License-Identifier: LGPL-3.0-or-later
#include "pictures.h"
#include <libheif/heif_components.h>
#include <inttypes.h>

static uint64_t digest(const uint8_t *data, size_t stride, int width, int height) {
    assert(data && stride >= (size_t)width);
    uint64_t h = UINT64_C(14695981039346656037);
    for (int y = 0; y < height; ++y)
        for (int x = 0; x < width; ++x)
            h = (h ^ data[stride * y + x]) * UINT64_C(1099511628211);
    return h;
}
static const uint16_t custom = 0x7999;
static uint32_t extra(heif_image *i, int w, int h, int bits) {
    uint32_t id = 0;
    OK(heif_image_add_component(i, w, h, custom, heif_component_datatype_unsigned_integer, bits, &id));
    size_t elements = 0;
    uint16_t *p = heif_image_get_component_uint16(i, id, &elements);
    assert(p && elements >= (size_t)w);
    for (int y = 0; y < h; ++y)
        for (int x = 0; x < w; ++x)
            p[y * elements + x] = (13 + x * 571 + y * 19) & ((1 << bits) - 1);
    return id;
}
static void retain(const char *path) {
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, path, NULL));
    heif_image_handle *h = NULL;
    heif_image *i = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    OK(heif_decode_image(h, &i, heif_colorspace_undefined, heif_chroma_undefined, NULL));
    size_t stride = 0;
    const uint8_t *y = heif_image_get_plane_readonly2(i, heif_channel_Y, &stride);
    uint64_t original = digest(y, stride, 128, 64);
    uintptr_t yaddr = (uintptr_t)y;
    uint32_t id = extra(i, 64, 64, 12);
    size_t pitch = 0;
    const uint8_t *a = heif_image_get_component_readonly(i, id, &pitch);
    uintptr_t addr = (uintptr_t)a;
    uint64_t before = digest(a, pitch, 128, 64);
    OK(heif_image_add_plane(i, heif_channel_Alpha, 64, 64, 10));
    extra(i, 64, 64, 16);
    heif_image_handle_release(h);
    heif_context_free(ctx);
    size_t ys = 0, as = 0, n = 0;
    const uint8_t *v = heif_image_get_plane_readonly2(i, heif_channel_Y, &ys);
    const uint8_t *q = heif_image_get_component_readonly(i, id, &as);
    const uint16_t *typed = heif_image_get_component_uint16_readonly(i, id, &n);
    assert(v && q && (const uint8_t *)typed == q && n * 2 == as);
    assert(original == digest(v, ys, 128, 64) && before == digest(q, as, 128, 64));
    printf("%u,%u,%d,%d,%d,%zu,%zu,%d,%d,%016" PRIx64 ",%016" PRIx64 "\n", id,
           heif_image_get_number_of_used_components(i),
           heif_image_get_bits_per_pixel_range(i, heif_channel_Y),
           heif_image_get_component_bits_per_pixel(i, id),
           heif_image_get_bits_per_pixel_range(i, heif_channel_Alpha), ys, as,
           (uintptr_t)v == yaddr && stride == ys, (uintptr_t)q == addr && pitch == as, original, before);
    heif_image_release(i);
}

static void channels(heif_image *i, const char *path) {
    FILE *f = fopen(path, "wb");
    assert(f);
    for (int ch = 0; ch <= 6; ++ch) {
        if (!heif_image_has_channel(i, ch))
            continue;
        int w = heif_image_get_width(i, ch), h = heif_image_get_height(i, ch);
        int depth = heif_image_get_bits_per_pixel_range(i, ch);
        size_t stride;
        const uint8_t *p = heif_image_get_plane_readonly2(i, ch, &stride);
        int bytes = w * (heif_image_get_bits_per_pixel(i, ch) / 8);
        assert(bytes > 0 && p && stride >= (size_t)bytes);
        printf(",%d.%d.%d.%d.%zu", ch, w, h, depth, stride);
        for (int y = 0; y < h; ++y)
            assert(fwrite(p + y * stride, 1, bytes, f) == (size_t)bytes);
    }
    assert(!fclose(f));
}
static void area(int x, int y, int width, int height, int depth, int with_component) {
    heif_image *i = raster(64, 64, heif_chroma_420, depth, 0, 1), *dst = NULL;
    uint32_t id = with_component ? extra(i, 64, 64, 16) : 0;
    heif_error e = heif_image_extract_area(i, x, y, width, height, NULL, &dst);
    heif_image_release(i);
    printf("%d/%d", e.code, e.subcode);
    if (!e.code) {
        printf(",%d,%u,%u", heif_image_get_chroma_format(dst), id,
               heif_image_get_number_of_used_components(dst));
        uint32_t ids[8] = {0};
        assert(heif_image_get_number_of_used_components(dst) <= 8);
        heif_image_get_used_component_ids(dst, ids);
        for (uint32_t k = 0; k < heif_image_get_number_of_used_components(dst); ++k) {
            uint32_t key = ids[k];
            if (heif_image_get_component_type(dst, key) != custom)
                continue;
            size_t stride = 0;
            const uint8_t *p = heif_image_get_component_readonly(dst, key, &stride);
            int w = heif_image_get_component_width(dst, key), h = heif_image_get_component_height(dst, key);
            assert(p && w > 0 && h > 0 && stride >= (size_t)w * 2);
            printf(",%u.%d.%d.%d.%zu", key, w, h, heif_image_get_component_bits_per_pixel(dst, key),
                   stride);
            FILE *f = fopen("component.raw", "wb");
            assert(f);
            for (int v = 0; v < h; ++v)
                assert(fwrite(p + v * stride, 2, w, f) == (size_t)w);
            assert(!fclose(f));
        }
        channels(dst, "area.raw");
        heif_image_release(dst);
    }
    putchar('\n');
}
static void scaled(int sampling, int bits, int flags) {
    heif_image *i = raster(127, 95, (heif_chroma)sampling, bits, bits, 1), *out = NULL;
    uint8_t icc[16384], back[sizeof icc] = {0};
    FILE *f = fopen("/usr/share/color/icc/sRGB.icc", "rb");
    assert(f);
    size_t n = fread(icc, 1, sizeof icc, f);
    assert(feof(f) && !fclose(f) && n > 0);
    if (flags & 1)
        OK(heif_image_set_raw_color_profile(i, "prof", icc, n));
    if (flags & 2) {
        heif_color_profile_nclx *p = heif_nclx_color_profile_alloc();
        p->color_primaries = (heif_color_primaries)9;
        p->transfer_characteristics = (heif_transfer_characteristics)16;
        p->matrix_coefficients = (heif_matrix_coefficients)9;
        p->full_range_flag = 1;
        OK(heif_image_set_nclx_color_profile(i, p));
        heif_nclx_color_profile_free(p);
    }
    if (flags & 4)
        heif_image_set_premultiplied_alpha(i, 1);
    OK(heif_image_scale_image(i, &out, 33, 17, NULL));
    heif_image_release(i);
    heif_color_profile_nclx *p = NULL;
    heif_error e = heif_image_get_nclx_color_profile(out, &p);
    size_t size = heif_image_get_raw_color_profile_size(out);
    if (size) {
        assert(size == n);
        OK(heif_image_get_raw_color_profile(out, back));
        assert(!memcmp(icc, back, n));
    }
    printf("%d,%zu,%d/%d,%d.%d.%d.%d", heif_image_is_premultiplied_alpha(out), size, e.code, e.subcode,
           p ? p->color_primaries : 0, p ? p->transfer_characteristics : 0, p ? p->matrix_coefficients : 0,
           p ? p->full_range_flag : 0);
    if (p)
        heif_nclx_color_profile_free(p);
    channels(out, "scaled.raw");
    heif_image_release(out);
    putchar('\n');
}
int main(int argc, char **argv) {
    assert(argc >= 4);
    init(argv[1]);
    if (!strcmp(argv[2], "retain"))
        retain(argv[3]);
    else if (!strcmp(argv[2], "area") && argc == 9)
        area(atoi(argv[3]), atoi(argv[4]), atoi(argv[5]), atoi(argv[6]), atoi(argv[7]), atoi(argv[8]));
    else if (!strcmp(argv[2], "scale") && argc == 6)
        scaled(atoi(argv[3]), atoi(argv[4]), atoi(argv[5]));
    else
        abort();
    heif_deinit();
}
