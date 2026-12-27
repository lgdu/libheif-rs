// SPDX-License-Identifier: LGPL-3.0-or-later
static void describe(heif_image_handle *h) {
    uint32_t ids[16];
    uint32_t n = heif_image_handle_get_number_of_components(h);
    assert(n <= 16);
    heif_image_handle_get_used_component_ids(h, ids);
    for (unsigned i = 0; i <= n; i++) {
        uint32_t id = i == n ? 0xffffffffu : ids[i];
        printf("handle-%u %u %d %d\n", id, heif_image_handle_get_component_type(h, id),
               heif_image_handle_get_component_bits_per_pixel(h, id),
               heif_image_handle_get_component_datatype(h, id));
    }
    printf("handle-null %d\n", heif_image_handle_get_component_bits_per_pixel(NULL, 1));
    heif_camera_intrinsic_matrix m;
    heif_error err = heif_image_handle_get_camera_intrinsic_matrix(h, &m);
    printf("intrinsic %d %d/%d", heif_image_handle_has_camera_intrinsic_matrix(h), err.code, err.subcode);
    if (!err.code)
        printf(" %.7f %.7f %.7f %.7f %.7f", m.focal_length_x, m.focal_length_y, m.principal_point_x,
               m.principal_point_y, m.skew);
    puts("");
    heif_camera_extrinsic_matrix *ex = NULL;
    err = heif_image_handle_get_camera_extrinsic_matrix(h, &ex);
    printf("extrinsic %d %d/%d", heif_image_handle_has_camera_extrinsic_matrix(h), err.code, err.subcode);
    if (!err.code) {
        double matrix[9];
        OK(heif_camera_extrinsic_matrix_get_rotation_matrix(ex, matrix));
        for (int i = 0; i < 9; i++)
            printf(" %.7f", matrix[i]);
        heif_camera_extrinsic_matrix_release(ex);
    }
    puts("");
    RC("rotation-null", heif_camera_extrinsic_matrix_get_rotation_matrix(NULL, NULL));
}

static void read_props(heif_context *c, heif_image_handle *h) {
    describe(h);
    heif_property_id props[256];
    uint32_t id = heif_image_handle_get_item_id(h);
    int n = heif_item_get_properties_of_type(c, id, heif_item_property_type_invalid, props, 256);
    printf("properties %u %d %d %d\n", id, n,
           heif_item_get_properties_of_type(c, id, heif_item_property_type_invalid, NULL, 0),
           heif_item_get_property_type(c, id, 0));
    for (int i = 0; i < n; i++) {
        uint32_t p = props[i];
        uint32_t tag = heif_item_get_property_type(c, id, p);
        if (tag == TAG("udes")) {
            heif_property_user_description *d = NULL;
            OK(heif_item_get_property_user_description(c, id, p, &d));
            printf("text-%u %d [%s][%s][%s][%s]\n", p, d->version, d->lang, d->name, d->description, d->tags);
            heif_property_user_description_release(d);
        } else if (tag == TAG("z135") || tag == TAG("uuid")) {
            size_t size = 0;
            uint8_t data[32] = {0}, type[16] = {0};
            OK(heif_item_get_property_raw_size(c, id, p, &size));
            assert(size <= sizeof data);
            OK(heif_item_get_property_raw_data(c, id, p, data));
            OK(heif_item_get_property_uuid_type(c, id, p, type));
            printf("raw-%u %08x %zu ", p, tag, size);
            for (size_t k = 0; k < size; k++)
                printf("%02x", data[k]);
            for (int k = 0; k < 16; k++)
                printf("%02x", type[k]);
            puts("");
        }
    }
    size_t size = 123;
    RC("wrong-type", heif_item_get_property_raw_size(c, id, 1, &size));
    RC("range", heif_item_get_property_raw_size(c, id, 999, &size));
    RC("no-item", heif_item_get_property_raw_size(c, 999, 1, &size));
    printf("on-error %zu\n", size);
    n = heif_item_get_transformation_properties(c, id, props, 256);
    printf("transform-count %d %d\n", n, heif_item_get_transformation_properties(c, id, NULL, 0));
    int w = 64, hgt = 64;
    for (int i = 0; i < n; i++) {
        uint32_t p = props[i];
        int r = heif_item_get_property_transform_rotation_ccw(c, id, p);
        int m = heif_item_get_property_transform_mirror(c, id, p);
        int l = -1, t = -1, right = -1, bottom = -1;
        heif_item_get_property_transform_crop_borders(c, id, p, w, hgt, &l, &t, &right, &bottom);
        printf("transform-%d %d %d %d %d %d %d\n", i, r, m, l, t, right, bottom);
        if (l != -1) {
            w -= l + right;
            hgt -= t + bottom;
        }
        if (r == 90 || r == 270) {
            int tmp = w;
            w = hgt;
            hgt = tmp;
        }
    }
    int limited = heif_item_get_properties_of_type(c, id, (heif_item_property_type)TAG("z135"), props, 2);
    printf("limited %d %d\n", limited, heif_item_get_transformation_properties(c, id, props, 1));
}

static void put_property(heif_context *c, uint32_t id, uint32_t type, const uint8_t *payload, size_t n) {
    OK(heif_item_add_raw_property(c, id, type, NULL, payload, n, 0, NULL));
}
static void add_props(heif_context *c, uint32_t id, int mode) {
    heif_property_user_description d = {1, "zh-CN", "相机", "P13.5", "a,b"};
    heif_property_id prop = 0;
    OK(heif_item_add_property_user_description(c, id, &d, &prop));
    printf("first %u\n", prop);
    d.lang = d.tags = NULL;
    OK(heif_item_add_property_user_description(c, id, &d, NULL));
    uint8_t uuid[16] = {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15};
    OK(heif_item_add_raw_property(c, id, TAG("uuid"), uuid, blob, sizeof blob, 0, &prop));
    printf("uuid %u\n", prop);
    RC("missing-uuid", heif_item_add_raw_property(c, id, TAG("uuid"), NULL, blob, 1, 0, NULL));
    if (mode == 1) {
        // Variable-length ipma entries past property 127, including required bits.
        for (int i = 0; i < 132; i++) {
            uint8_t bytes[] = {(uint8_t)i, 0, (uint8_t)(255 - i)};
            OK(heif_item_add_raw_property(c, id, TAG("z135"), NULL, bytes, sizeof bytes, 0, &prop));
        }
        printf("wide %u\n", prop);
    } else if (mode == 2) {
        uint8_t intr[] = {0, 4, 4, 1, 0, 0, 0, 20, 0, 0, 0, 8, 0, 0, 0, 6, 0, 0, 0, 21, 0, 0, 0, 1};
        uint8_t extr[] = {0, 0, 0, 8, 0, 0, 0, 0, 0x20, 0};
        uint8_t rot = 1, mirror = 1;
        uint8_t crop[] = {0, 0, 0, 56, 0, 0, 0, 1, 0, 0, 0, 48, 0, 0, 0, 1,
                          0, 0, 0, 1,  0, 0, 0, 1, 0, 0, 0, 0,  0, 0, 0, 1};
        put_property(c, id, TAG("cmin"), intr, sizeof intr);
        put_property(c, id, TAG("cmex"), extr, sizeof extr);
        put_property(c, id, TAG("clap"), crop, sizeof crop);
        put_property(c, id, TAG("irot"), &rot, 1);
        put_property(c, id, TAG("imir"), &mirror, 1);
    } else {
        OK(heif_item_add_raw_property(c, id, TAG("z135"), NULL, blob, sizeof blob, mode == 3, &prop));
        printf("raw %u\n", prop);
    }
}
