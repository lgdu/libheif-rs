// SPDX-License-Identifier: LGPL-3.0-or-later
// Run the same executable against original 1.23.7 and Rust. Only the
// "convert" operation uses the Rust opt-in to transfer camera properties.
#include "author.h"
#include <libheif/heif_components.h>
#include <arpa/inet.h>

enum { width = 128, height = 64 };

static void add(heif_context *ctx, heif_item_id id, uint32_t tag, const uint8_t *uuid,
                const void *data, size_t size) {
    heif_property_id prop = 0;
    OK(heif_item_add_raw_property(ctx, id, uuid ? TAG("uuid") : tag, uuid, data, size, 0, &prop));
    assert(prop != 0);
}

static void set_camera(heif_context *ctx, heif_item_id id, unsigned variant) {
    static const uint8_t cmin[] = {
        0x22,0xcc,0x04,0xc7,0xd6,0xd9,0x4e,0x07,0x9d,0x90,0x4e,0xb6,0xec,0xba,0xf3,0xa3
    };
    static const uint8_t cmex[] = {
        0x43,0x63,0xe9,0x14,0x5b,0x7d,0x4a,0xab,0x97,0xae,0xbe,0xa6,0x98,0x03,0xb4,0x34
    };
    if (variant >= 6) {
        // Crop [32,96) x [16,48), then (optionally) rotate and mirror.
        uint32_t clap[] = {64, 1, 32, 1, 0, 1, 0, 1};
        uint32_t matrix[] = {0xc00, 4096, 2048, 2048};
        const uint8_t pose[] = {0,0,0,1, 0,0,0,9};
        const uint8_t one = 1;
        for (int j = 0; j < 8; ++j) clap[j] = htonl(clap[j]);
        for (int j = 0; j < 4; ++j) matrix[j] = htonl(matrix[j]);
        add(ctx, id, TAG("cmin"), NULL, matrix, sizeof matrix);
        add(ctx, id, TAG("cmex"), NULL, pose, sizeof pose);
        add(ctx, id, TAG("clap"), NULL, clap, sizeof clap);
        if (variant == 7) add(ctx, id, TAG("irot"), NULL, &one, 1);
        add(ctx, id, TAG("imir"), NULL, &one, 1);
        return;
    }
    // Negative focal length, singular matrix, Q31 boundaries and an
    // isotropic calibration with unused skew precision, respectively.
    uint32_t intr[][6] = {
        {0xc00, -2048, -512, 6144},
        {0x1f1001, 0, 32768, -16384, -81920, -1073741824},
        {0x1f1f01, 2147483647, 0x80000000, 1073741824, 1, -1},
        {0x1f0c00, 4096, 2048, 2048}
    };
    const unsigned i = variant % 4;
    for (int j = 0; j < 6; ++j) intr[i][j] = htonl(intr[i][j]);
    add(ctx, id, TAG("cmin"), variant == 4 ? cmin : NULL, intr[i], i == 0 || i == 3 ? 16 : 24);

    if (i == 0) {
        // X, Z (explicit zero), 16-bit quaternion, world ID zero.
        const uint8_t raw[] = {0,0,0,45, 0xff,0xff,0xff,0xec, 0,0,0,0,
                               0x20,0,0xe0,0,0x20,0, 0,0,0,0};
        add(ctx, id, TAG("cmex"), variant == 4 ? cmex : NULL, raw, sizeof raw);
    } else {
        // 32-bit half turn, explicit Y zero, absent orientation with
        // the high-precision flag set. All have a world ID.
        uint32_t ex[][6] = {{0}, {0x3a, 0, 0, 0, -1073741824, 0xffffffff}, {0x22, 0, 0}, {0x30, 0}};
        for (int j = 0; j < 6; ++j) ex[i][j] = htonl(ex[i][j]);
        add(ctx, id, TAG("cmex"), NULL, ex[i], i == 1 ? 24 : i == 2 ? 12 : 8);
    }
    if (variant == 5) {
        // Fraction reduction, odd quarter-turn and horizontal reflection.
        uint32_t clap[] = {117, 2, 87, 2, 33333, 99999, 3, 4};
        for (int j = 0; j < 8; ++j) clap[j] = htonl(clap[j]);
        const uint8_t rot = 1, mirror = 1;
        add(ctx, id, TAG("clap"), NULL, clap, sizeof clap);
        add(ctx, id, TAG("irot"), NULL, &rot, 1);
        add(ctx, id, TAG("imir"), NULL, &mirror, 1);
    }
}

static heif_image *make_image(void) {
    heif_image *im = NULL;
    OK(heif_image_create(width, height, heif_colorspace_RGB, heif_chroma_444, &im));
    for (int c = heif_channel_R; c <= heif_channel_B; ++c) {
        OK(heif_image_add_plane(im, c, width, height, 8));
        size_t stride;
        uint8_t *p = heif_image_get_plane2(im, c, &stride);
        fill(p, stride, width, height, 1);
    }
    return im;
}

enum transport { no_copy, preserve, expect_rejection };

static void save(const char *path, const char *fmt, int variant, heif_image *im, enum transport mode) {
    heif_context *ctx = heif_context_alloc();
    heif_encoder *enc = NULL;
    assert(!strcmp(fmt, "heic") || !strcmp(fmt, "avif") || !strcmp(fmt, "unci"));
    heif_compression_format codec = !strcmp(fmt, "avif") ? heif_compression_AV1
                                    : !strcmp(fmt, "heic") ? heif_compression_HEVC
                                                           : heif_compression_uncompressed;
    OK(heif_context_get_encoder_for_format(ctx, codec, &enc));
    if (codec == heif_compression_HEVC)
        OK(heif_encoder_set_parameter(enc, "x265:pools", "none"));
    if (mode != no_copy)
        OK(heif_encoder_set_parameter(enc, "libheif-rs:preserve-capture", "true"));
    heif_image_handle *h = NULL;
    heif_error result = heif_context_encode_image(ctx, im, enc, NULL, &h);
    if (mode == expect_rejection) {
        assert(result.code == heif_error_Unsupported_feature && !h);
        assert(heif_context_get_number_of_top_level_images(ctx) == 0);
    } else {
        OK(result);
        if (variant >= 0)
            set_camera(ctx, heif_image_handle_get_item_id(h), variant);
        OK(heif_context_write_to_file(ctx, path));
        heif_image_handle_release(h);
    }
    heif_encoder_release(enc);
    heif_context_free(ctx);
}

static void report(const heif_image_handle *h) {
    heif_camera_intrinsic_matrix k;
    OK(heif_image_handle_get_camera_intrinsic_matrix(h, &k));
    printf("%.15g %.15g %.15g %.15g %.15g", k.focal_length_x, k.focal_length_y,
           k.principal_point_x, k.principal_point_y, k.skew);
    heif_camera_extrinsic_matrix *m = NULL;
    OK(heif_image_handle_get_camera_extrinsic_matrix(h, &m));
    double a[9];
    OK(heif_camera_extrinsic_matrix_get_rotation_matrix(m, a));
    for (int i = 0; i < 9; ++i) printf(" %.15g", a[i]);
    puts("");
    heif_camera_extrinsic_matrix_release(m);
}

enum view { metadata, raster, display, bake, quarter, baked, pixels, turned };

static void check_view(const heif_image *im, enum view mode) {
    const int turn = mode == quarter || mode == turned;
    const int w = turn ? 32 : 64, h = turn ? 64 : 32;
    assert(heif_image_get_primary_width(im) == w && heif_image_get_primary_height(im) == h);
    if (mode != baked) {
        for (int c = heif_channel_R; c <= heif_channel_B; ++c) {
            size_t stride;
            const uint8_t *p = heif_image_get_plane_readonly2(im, c, &stride);
            assert(p && stride >= (size_t)w);
            for (int y = 0; y < h; ++y) for (int x = 0; x < w; ++x) {
                int u = 95 - (turn ? y : x);
                int v = turn ? 47 - x : 16 + y;
                assert(p[y * stride + x] == (uint8_t)(u * 3 + v * 7));
            }
        }
    }
    if (mode == pixels || mode == turned) return;
    uint32_t n, nr, nc, np, rows[3], cols[3];
    heif_bad_pixel pos[2];
    int applied;
    assert(heif_image_get_number_of_sensor_bad_pixels_maps(im) == 1);
    OK(heif_image_get_sensor_bad_pixels_map_info(im, 0, &n, &applied, &nr, &nc, &np));
    assert(!n && applied && nr == (turn ? 3u : 2u) && nc == (turn ? 2u : 3u) && np == 2);
    OK(heif_image_get_sensor_bad_pixels_map_data(im, 0, NULL, rows, cols, pos));
    const uint32_t *u = turn ? rows : cols, *v = turn ? cols : rows;
    assert(u[0] == 63 && u[1] == 51 && u[2] == 0);
    assert(v[0] == (turn ? 31u : 0u) && v[1] == (turn ? 16u : 15u));
    assert(pos[0].row == (turn ? 61u : 1u) && pos[0].column == (turn ? 30u : 61u));
    assert(pos[1].row == (turn ? 0u : 31u) && pos[1].column == 0);
}

static heif_image *load(const char *path, enum view mode) {
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, path, NULL));
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    heif_image *im = NULL;
    if (mode != metadata) {
        heif_decoding_options *options = heif_decoding_options_alloc();
        options->ignore_transformations = mode == raster;
        OK(heif_decode_image(h, &im, heif_colorspace_RGB, heif_chroma_444, options));
        heif_decoding_options_free(options);
        if (mode >= bake) {
            check_view(im, mode);
        } else {
            assert(heif_image_get_primary_width(im) == (mode == raster ? width : 44));
            assert(heif_image_get_primary_height(im) == (mode == raster ? height : 59));
        }
    } else {
        report(h);
    }
    heif_image_handle_release(h);
    heif_context_free(ctx);
    return im;
}

int main(int argc, char **argv) {
    assert(argc == 4 || argc == 6);
    init(argv[1]);
    if (!strcmp(argv[2], "read")) {
        assert(argc == 4);
        load(argv[3], metadata);
    } else if (argc == 4) {
        enum view mode = !strcmp(argv[2], "baked") ? baked : !strcmp(argv[2], "turned") ? turned : pixels;
        heif_image_release(load(argv[3], mode));
    } else {
        assert(argc == 6);
        const char *op = argv[2], *fmt = argv[3], *in = argv[4], *out = argv[5];
        heif_image *im;
        if (!strcmp(op, "write")) {
            assert(strlen(in) == 1 && in[0] >= '0' && in[0] <= '7');
            im = make_image();
            if (in[0] >= '6') {
                const uint32_t rows[] = {0, 16, 31, 63}, cols[] = {0, 32, 44, 95, 111};
                const heif_bad_pixel positions[] = {{1,2}, {17,34}, {47,95}, {48,96}};
                OK(heif_image_add_sensor_bad_pixels_map(im, 0, NULL, 1, 4, rows, 5, cols, 4, positions));
            }
            save(out, fmt, in[0] - '0', im, no_copy);
        } else if (!strcmp(op, "unpad")) {
            im = load(in, baked);
            save(out, fmt, -1, im, preserve);
        } else if (!strcmp(op, "bake") || !strcmp(op, "quarter")) {
            int turn = !strcmp(op, "quarter");
            im = load(in, turn ? quarter : bake);
            save(out, fmt, -1, im, turn ? expect_rejection : preserve);
        } else {
            im = load(in, !strcmp(op, "display") ? display : raster);
            if (!strcmp(op, "convert")) {
                save(out, fmt, -1, im, preserve);
            } else {
                if (!strcmp(op, "guard")) {
                    save(out, fmt, -1, im, no_copy);
                    // Returning to the original dimensions cannot repair
                    // a changed coordinate system.
                    OK(heif_image_crop(im, 2, 0, 0, 0));
                    heif_image *resized = NULL;
                    OK(heif_image_scale_image(im, &resized, width, height, NULL));
                    heif_image_release(im);
                    im = resized;
                } else {
                    assert(!strcmp(op, "display") || !strcmp(op, "malformed"));
                }
                save(NULL, fmt, -1, im, expect_rejection);
            }
        }
        heif_image_release(im);
    }
    heif_deinit();
}
