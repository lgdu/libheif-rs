// SPDX-License-Identifier: LGPL-3.0-or-later
// Shared by the C11 and C++17 clients. Check pointers within a process only.
static void components(void) {
    heif_image *im = NULL;
    OK(heif_image_create(513, 7, heif_colorspace_custom, heif_chroma_planar, &im));
    uint32_t id = 0;
    OK(heif_image_add_component(im, 513, 7, 4, (heif_component_datatype)0, 7, &id));
    size_t row = 0, step = 0;
    uint8_t *base = heif_image_get_component(im, id, &row);
    assert(base && row >= 513 && id == 1);
    base[row * 6 + 512] = 37;
    // A conventional plane added later must not change existing component IDs.
    OK(heif_image_add_plane(im, heif_channel_G, 513, 7, 8));
    printf("mixed %u %u %d %zu\n", heif_image_get_component_type(im, 1), heif_image_get_component_type(im, 2),
           base == heif_image_get_component_readonly(im, 1, NULL), row);
    for (unsigned j = 0; j < 3; ++j) {
        const char *content[] = {"first", "second", ""};
        OK(heif_image_set_gimi_component_content_id(im, 1, content[j]));
    }
    RC("content-missing", heif_image_set_gimi_component_content_id(im, 98, "missing"));
    RC("content-null", heif_image_set_gimi_component_content_id(im, 1, NULL));
#define T(label, ty, fmt, depth)                                                                             \
    do {                                                                                                     \
        OK(heif_image_add_component(im, 512, 3, 4, (heif_component_datatype)fmt, depth, &id));               \
        ty *dst = heif_image_get_component_##label(im, id, &step);                                           \
        assert(dst && step >= 512);                                                                           \
        memset(dst + 2 * step + 511, id, sizeof(ty));                                                        \
        const ty *src = heif_image_get_component_##label##_readonly(im, id, &row);                           \
        assert(dst == src && step == row && ((const uint8_t *)(src + 2 * row + 511))[0] == id);              \
        assert(heif_image_get_component_readonly(im, id, NULL) == (const uint8_t *)dst);                     \
        /* Wrong-type access is a byte alias. Never dereference as an incompatible type. */                  \
        const ty *alias = heif_image_get_component_##label##_readonly(im, 1, &step);                         \
        assert((const void *)alias == base && alias == heif_image_get_component_##label(im, 1, NULL));       \
        printf("type-" #label " %u %zu %zu\n", id, row, step);                                               \
        assert(!heif_image_get_component_##label(im, 0, &row) && !row);                                      \
        assert(!heif_image_get_component_##label##_readonly(NULL, id, &step) && !step);                      \
    } while (0)
    T(uint16, uint16_t, 0, 10);
    T(uint32, uint32_t, 0, 24);
    T(uint64, uint64_t, 0, 55);
    T(int8, int8_t, 3, 8);
    T(int16, int16_t, 3, 16);
    T(int32, int32_t, 3, 32);
    T(int64, int64_t, 3, 64);
    T(float32, float, 1, 32);
    T(float64, double, 1, 64);
    T(complex32, heif_complex32, 2, 64);
    T(complex64, heif_complex64, 2, 128);
#undef T
    OK(heif_image_add_component(im, 13, 5, 0x8002, (heif_component_datatype)0, 11, &id));
    OK(heif_image_add_component(im, 13, 3, 0x8002, (heif_component_datatype)0, 11, &id));
    uint32_t ids[16];
    assert(heif_image_get_number_of_used_components(im) == 15);
    heif_image_get_used_component_ids(im, ids);
    for (unsigned i = 0; i < 15; ++i) {
        uint32_t k = ids[i];
        printf("component-%u %u %u %d %u %d %d\n", k, heif_image_get_component_width(im, k),
               heif_image_get_component_height(im, k), heif_image_get_component_channel(im, k),
               heif_image_get_component_type(im, k), heif_image_get_component_datatype(im, k),
               heif_image_get_component_bits_per_pixel(im, k));
    }
    assert(base == heif_image_get_component_readonly(im, 1, &row) && base[row * 6 + 512] == 37);
    assert(heif_image_get_component(im, 14, NULL) != heif_image_get_component(im, 15, NULL));
    printf("missing %d %u\n", heif_image_get_component_channel(NULL, 1),
           heif_image_get_component_type(im, 0));
    RC("no-width", heif_image_add_component(im, 0, 3, 4, (heif_component_datatype)0, 8, NULL));
    RC("no-depth", heif_image_add_component(im, 3, 3, 4, (heif_component_datatype)0, 0, NULL));
    RC("depth-limit", heif_image_add_component(im, 3, 3, 4, (heif_component_datatype)0, 129, NULL));
    RC("negative", heif_image_add_component(im, -1, 3, 4, (heif_component_datatype)0, 8, NULL));
    heif_image_release(im);
    OK(heif_image_create(17, 9, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, &im));
    OK(heif_image_add_plane(im, heif_channel_interleaved, 17, 9, 8));
    assert(heif_image_get_number_of_used_components(im) == 4);
    for (id = 1; id <= 4; ++id) {
        assert(heif_image_get_component(im, id, &row) ==
               heif_image_get_plane2(im, heif_channel_interleaved, &step));
        assert(row == step);
        printf("packed-%u %u %d %zu\n", id, heif_image_get_component_type(im, id),
               heif_image_get_component_channel(im, id), row);
    }
    heif_image_release(im);
}

static void sensors(void) {
    heif_image *im = NULL;
    OK(heif_image_create(9, 5, heif_colorspace_filter_array, heif_chroma_planar, &im));
    uint32_t id, r, b;
    OK(heif_image_add_component(im, 9, 5, 11, (heif_component_datatype)0, 12, &id));
    OK(heif_image_add_bayer_component(im, 4, &r));
    OK(heif_image_add_bayer_component(im, 6, &b));
    RC("bayer-null", heif_image_add_bayer_component(im, 4, NULL));
    size_t stride = 33;
    assert(!heif_image_get_component(im, r, &stride) && !stride);
    printf("bayer-ref %u %d %u\n", r, heif_image_get_component_datatype(im, r),
           heif_image_get_component_width(im, r));
    heif_bayer_pattern_pixel sites[] = {{r, 1.5f}, {b, -0.125f}, {r, 0}}, readback[3];
    uint16_t x = 7, y = 9;
    assert(!heif_image_get_bayer_pattern_size(im, id, &x, &y) && !x && !y);
    RC("missing-pattern", heif_image_get_bayer_pattern(im, id, readback));
    OK(heif_image_set_bayer_pattern(im, id, 1, 1, sites));
    OK(heif_image_set_bayer_pattern(im, r, 3, 1, sites));
    assert(heif_image_get_bayer_pattern_size(im, id, &x, &y));
    OK(heif_image_get_bayer_pattern(im, id, readback));
    printf("bayer-replace %u %u %d\n", x, y, x == 3 && !memcmp(sites, readback, sizeof sites));
    uint32_t ids[] = {r, b, r}, out[3] = {0}, n = 0, nr = 0, nc = 0, np = 0;
    float a[] = {-0.0f, heif_polarization_angle_no_filter(), 45.25f}, g[] = {1.25f, -2, 3}, buf[3], other[3];
    OK(heif_image_add_polarization_pattern(im, 3, ids, 3, 1, a));
    OK(heif_image_add_polarization_pattern(im, 0, NULL, 1, 1, g));
    OK(heif_image_get_polarization_pattern_info(im, 0, &n, &x, &y));
    OK(heif_image_get_polarization_pattern_data(im, 0, out, buf));
    assert(!memcmp(ids, out, sizeof ids) && !memcmp(a, buf, sizeof a));
    printf("polar %d %u %u %u %d %d\n", heif_image_get_number_of_polarization_patterns(im), n, x, y,
           heif_image_get_polarization_pattern_index_for_component(im, b),
           heif_image_get_polarization_pattern_index_for_component(im, id));
    RC("polar-null", heif_image_get_polarization_pattern_data(im, 0, out, NULL));
    RC("polar-index", heif_image_get_polarization_pattern_info(im, -1, NULL, NULL, NULL));
    RC("polar-size", heif_image_add_polarization_pattern(im, 0, NULL, 0, 1, NULL));
    int applied = 0;
    heif_bad_pixel pixels[] = {{0, 3}, {1, 2}}, dst[2];
    OK(heif_image_add_sensor_bad_pixels_map(im, 3, ids, -1, 2, ids, 0, NULL, 2, pixels));
    OK(heif_image_add_sensor_bad_pixels_map(im, 0, NULL, 0, 0, NULL, 0, NULL, 0, NULL));
    OK(heif_image_get_sensor_bad_pixels_map_info(im, 0, &n, &applied, &nr, &nc, &np));
    OK(heif_image_get_sensor_bad_pixels_map_data(im, 0, out, NULL, NULL, dst));
    assert(!memcmp(ids, out, sizeof ids) && !memcmp(pixels, dst, sizeof pixels));
    printf("bad %d %u %d %u %u %u\n", heif_image_get_number_of_sensor_bad_pixels_maps(im), n, applied, nr, nc,
           np);
    RC("bad-index", heif_image_get_sensor_bad_pixels_map_data(im, 2, NULL, NULL, NULL, NULL));
    RC("bad-null", heif_image_add_sensor_bad_pixels_map(im, 0, NULL, 1, 1, NULL, 0, NULL, 0, NULL));
    OK(heif_image_add_sensor_nuc(im, 3, ids, 7, 1, 3, g, a));
    OK(heif_image_add_sensor_nuc(im, 0, NULL, 0, 3, 1, a, g));
    OK(heif_image_get_sensor_nuc_info(im, 0, &n, &applied, &nr, &nc));
    OK(heif_image_get_sensor_nuc_data(im, 0, out, buf, other));
    assert(!memcmp(ids, out, sizeof ids) && !memcmp(buf, g, sizeof g) && !memcmp(other, a, sizeof a));
    printf("nuc %d %u %d %u %u\n", heif_image_get_number_of_sensor_nucs(im), n, applied, nr, nc);
    RC("nuc-size", heif_image_add_sensor_nuc(im, 0, NULL, 1, 0, 0, g, a));
    RC("nuc-index", heif_image_get_sensor_nuc_info(im, 2, NULL, NULL, NULL, NULL));
    heif_image_release(im);
}
