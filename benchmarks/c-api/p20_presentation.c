// SPDX-License-Identifier: LGPL-3.0-or-later
// The same libheif client inspects both providers. Build with USE_AVIF for
// an independent strict reader that actually selects from the altr group.
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>

static uint64_t digest(const uint8_t *data, size_t length) {
    uint64_t hash = UINT64_C(14695981039346656037);
    for (size_t i = 0; i < length; ++i)
        hash = (hash ^ data[i]) * UINT64_C(1099511628211);
    return hash;
}

#ifdef USE_AVIF
#include <avif/avif.h>
int main(int argc, char **argv) {
    if (argc != 2) return 2;
    avifDecoder *d = avifDecoderCreate();
    if (!d) return 1;
    d->strictFlags = AVIF_STRICT_ENABLED;
    d->imageContentToDecode = AVIF_IMAGE_CONTENT_ALL;
    avifResult r = avifDecoderSetIOFile(d, argv[1]);
    if (r == AVIF_RESULT_OK) r = avifDecoderParse(d);
    if (r == AVIF_RESULT_OK) r = avifDecoderNextImage(d);
    if (r != AVIF_RESULT_OK) {
        fprintf(stderr, "%s %s\n", avifResultToString(r), d->diag.error);
        return 1;
    }
    const avifImage *base = d->image;
    const avifGainMap *gain = base->gainMap;
    printf("%u %u %u %u %d %zu %016" PRIx64 " %u %u", base->width, base->height,
           base->depth, !!base->alphaPlane, base->alphaPremultiplied, base->icc.size,
           digest(base->icc.data, base->icc.size), base->clli.maxCLL, base->clli.maxPALL);
    if (gain) {
        if (!gain->image || !gain->image->yuvPlanes[0]) return 1;
        printf(" %u %u %zu %016" PRIx64 " %u %u", gain->image->width, gain->image->height,
               gain->altICC.size, digest(gain->altICC.data, gain->altICC.size),
               gain->altCLLI.maxCLL, gain->altCLLI.maxPALL);
    }
    puts("");
    avifDecoderDestroy(d);
    return 0;
}
#else
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <libheif/heif_properties.h>
#define CHECK(call) do { heif_error e = (call); if (e.code) { \
    fprintf(stderr, "line %d %s\n", __LINE__, e.message); return 1; }} while (0)

static int properties(heif_context *ctx, heif_item_id id, uint32_t type) {
    return heif_item_get_properties_of_type(ctx, id, (heif_item_property_type)type, NULL, 0);
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    CHECK(heif_init(NULL));
    heif_context *ctx = heif_context_alloc();
    if (!ctx) return 1;
    CHECK(heif_context_read_from_file(ctx, argv[1], NULL));
    heif_item_id base;
    CHECK(heif_context_get_primary_image_ID(ctx, &base));
    int n = 0;
    heif_entity_group *groups = heif_context_get_entity_groups(ctx, heif_entity_group_altr, base, &n);
    if (!groups || n != 1 || groups[0].num_entities != 2 || !groups[0].entities) return 1;
    const int alternate = groups[0].entities[0] != base;
    heif_item_id tone = groups[0].entities[!alternate];
    if (groups[0].entities[alternate] != base ||
        heif_item_get_item_type(ctx, tone) != heif_fourcc('t','m','a','p')) return 1;
    heif_entity_groups_release(groups, n);
    printf("%u %u %d", base, tone, alternate);
    for (int i = 0; i < 2; ++i) {
        heif_item_id id = i ? tone : base;
        printf(" %d %d %d", properties(ctx, id, heif_fourcc('c','o','l','r')),
               properties(ctx, id, heif_fourcc('c','l','l','i')),
               properties(ctx, id, heif_fourcc('m','d','c','v')));
    }
    heif_image_handle *h = NULL;
    CHECK(heif_context_get_primary_image_handle(ctx, &h));
    size_t length = heif_image_handle_get_raw_color_profile_size(h);
    uint8_t *profile = length ? malloc(length) : NULL;
    if (length && !profile) return 1;
    if (length) CHECK(heif_image_handle_get_raw_color_profile(h, profile));
    printf(" %zu %016" PRIx64, length, digest(profile, length));
    free(profile);
    if (heif_image_handle_has_content_light_level(h)) {
        heif_content_light_level light;
        if (!heif_image_handle_get_content_light_level(h, &light)) return 1;
        printf(" %u %u", light.max_content_light_level, light.max_pic_average_light_level);
    }
    if (heif_image_handle_has_mastering_display_colour_volume(h)) {
        heif_mastering_display_colour_volume m;
        if (!heif_image_handle_get_mastering_display_colour_volume(h, &m)) return 1;
        for (int i = 0; i < 3; ++i)
            printf(" %u %u", m.display_primaries_x[i], m.display_primaries_y[i]);
        printf(" %u %u %u %u", m.white_point_x, m.white_point_y,
               m.max_display_mastering_luminance, m.min_display_mastering_luminance);
    }
    puts("");
    heif_image_handle_release(h);
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
#endif
