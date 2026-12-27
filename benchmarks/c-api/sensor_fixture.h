// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once
#include "author.h"
#include <libheif/heif_components.h>

static const float gain[] = {1, 2, 3.25f, 4}, offset[] = {-1, 0, 1, 2.5f};
static const uint32_t rows[] = {7, 12}, cols[] = {15};
static const heif_bad_pixel defects[] = {{3, 2}, {22, 11}};

static void add_tables(heif_image *im) {
    uint32_t ids[3];
    assert(heif_image_get_number_of_used_components(im) == 3);
    heif_image_get_used_component_ids(im, ids);
    assert(ids[0] == 1 && ids[1] == 2 && ids[2] == 3);
    uint32_t rb[] = {ids[2], ids[0], ids[2]};
    float angles[] = {0, 45, 90, heif_polarization_angle_no_filter()}, green[] = {135};
    OK(heif_image_add_polarization_pattern(im, 3, rb, 2, 2, angles));
    OK(heif_image_add_polarization_pattern(im, 1, ids + 1, 1, 1, green));
    OK(heif_image_add_sensor_bad_pixels_map(im, 0, NULL, 1, 2, rows, 1, cols, 2, defects));
    OK(heif_image_add_sensor_nuc(im, 3, rb, 0, 2, 2, gain, offset));
    assert(heif_image_get_number_of_polarization_patterns(im) == 2 &&
           heif_image_get_number_of_sensor_bad_pixels_maps(im) == 1 &&
           heif_image_get_number_of_sensor_nucs(im) == 1);
}

static void verify_tables(const heif_image *im, const char *fmt, int expected) {
    int pol = heif_image_get_number_of_polarization_patterns(im);
    int bad = heif_image_get_number_of_sensor_bad_pixels_maps(im);
    int nuc = heif_image_get_number_of_sensor_nucs(im);
    printf("sensor-%s,pol=%d bad=%d nuc=%d", fmt, pol, bad, nuc);
    if (!expected) {
        assert(!pol && !bad && !nuc);
        puts("");
        return;
    }
    assert(pol == 2 && bad == 1 && nuc == 1);
    assert(heif_image_get_component_channel(im, 1) == heif_channel_R);
    assert(heif_image_get_component_channel(im, 2) == heif_channel_G);
    assert(heif_image_get_component_channel(im, 3) == heif_channel_B);
    uint32_t n, ids[2], nr, nc, np, rr[2], cc[1], w, h;
    int applied;
    uint16_t pw, ph;
    float data[4], offsets[4];
    heif_bad_pixel px[2];
    OK(heif_image_get_polarization_pattern_info(im, 0, &n, &pw, &ph));
    assert(n == 2 && pw == 2 && ph == 2);
    OK(heif_image_get_polarization_pattern_data(im, 0, ids, data));
    assert(ids[0] == 1 && ids[1] == 3);
    assert(data[0] == 0 && data[1] == 45 && data[2] == 90 && heif_polarization_angle_is_no_filter(data[3]));
    OK(heif_image_get_polarization_pattern_info(im, 1, &n, &pw, &ph));
    assert(n == 1 && pw == 1 && ph == 1);
    OK(heif_image_get_polarization_pattern_data(im, 1, ids, data));
    assert(ids[0] == 2 && data[0] == 135);
    assert(heif_image_get_polarization_pattern_index_for_component(im, 2) == 1);
    OK(heif_image_get_sensor_bad_pixels_map_info(im, 0, &n, &applied, &nr, &nc, &np));
    assert(!n && applied == 1 && nr == 2 && nc == 1 && np == 2);
    OK(heif_image_get_sensor_bad_pixels_map_data(im, 0, NULL, rr, cc, px));
    assert(!memcmp(rr, rows, sizeof rows) && !memcmp(cc, cols, sizeof cols));
    for (int k = 0; k < 2; k++)
        assert(px[k].row == defects[k].row && px[k].column == defects[k].column);
    OK(heif_image_get_sensor_nuc_info(im, 0, &n, &applied, &w, &h));
    assert(n == 2 && !applied && w == 2 && h == 2);
    OK(heif_image_get_sensor_nuc_data(im, 0, ids, data, offsets));
    assert(ids[0] == 1 && ids[1] == 3);
    assert(!memcmp(data, gain, sizeof gain) && !memcmp(offsets, offset, sizeof offset));
    puts(" ids=1+3/2/all/1+3 angles=ok defects=ok gains=ok offsets=ok");
}

static heif_image *sensor_image(void) {
    heif_image *im = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_444, &im));
    for (int c = heif_channel_R; c <= heif_channel_B; ++c) {
        OK(heif_image_add_plane(im, c, 64, 64, 8));
        size_t stride;
        uint8_t *p = heif_image_get_plane2(im, c, &stride);
        fill(p, stride, 64, 64, 1);
    }
    add_tables(im);
    return im;
}
