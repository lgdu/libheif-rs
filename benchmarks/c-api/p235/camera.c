// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile against upstream 1.23.7. A new encoder and context per output
// ensure failed calibration cannot leak into the following transaction.
#include "../author.h"
#include <arpa/inet.h>

static void add(heif_context *ctx, uint32_t id, uint32_t tag, const void *p, size_t n) {
    heif_property_id prop = 0;
    OK(heif_item_add_raw_property(ctx, id, tag, NULL, p, n, 0, &prop));
    assert(prop);
}
static void words(heif_context *ctx, uint32_t id, uint32_t tag, uint32_t *p, int n) {
    for (int i = 0; i < n; i++)
        p[i] = htonl(p[i]);
    add(ctx, id, tag, p, 4 * n);
}
static heif_image *create(void) {
    heif_image *im = NULL;
    OK(heif_image_create(128, 128, heif_colorspace_RGB, heif_chroma_444, &im));
    for (int c = heif_channel_R; c <= heif_channel_B; c++) {
        OK(heif_image_add_plane(im, c, 128, 128, 8));
        size_t stride = 0;
        uint8_t *data = heif_image_get_plane2(im, c, &stride);
        fill(data, stride, 128, 128, 1);
    }
    return im;
}
static heif_image *read_image(const char *name, int inspect) {
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, name, NULL));
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    assert(heif_image_handle_get_width(h) == 64 && heif_image_handle_get_height(h) == 64);
    if (inspect) {
        heif_camera_intrinsic_matrix k;
        OK(heif_image_handle_get_camera_intrinsic_matrix(h, &k));
        printf("%.17g,%.17g,%.17g,%.17g,%.17g", k.focal_length_x, k.focal_length_y, k.principal_point_x,
               k.principal_point_y, k.skew);
        heif_camera_extrinsic_matrix *pose = NULL;
        OK(heif_image_handle_get_camera_extrinsic_matrix(h, &pose));
        double r[9];
        OK(heif_camera_extrinsic_matrix_get_rotation_matrix(pose, r));
        for (int i = 0; i < 9; i++)
            printf(",%.17g", r[i]);
        puts("");
        heif_camera_extrinsic_matrix_release(pose);
    }
    heif_image *im = NULL;
    OK(heif_decode_image(h, &im, heif_colorspace_RGB, heif_chroma_444, NULL));
    assert(heif_image_get_primary_width(im) == 64 && heif_image_get_primary_height(im) == 64);
    heif_image_handle_release(h);
    heif_context_free(ctx);
    return im;
}
int main(int argc, char **argv) {
    assert(argc == 4 || argc == 6 || argc == 7);
    init(argv[1]);
    if (argc == 4) {
        heif_image_release(read_image(argv[3], 1));
    } else {
        const int create_source = argc == 7, strict = !strcmp(argv[2], "strict");
        heif_image *im = create_source ? create() : read_image(argv[4], 0);
        heif_context *ctx = heif_context_alloc();
        heif_encoder *enc = NULL;
        int heic = !strcmp(argv[3], "heic");
        OK(heif_context_get_encoder_for_format(ctx, heic ? heif_compression_HEVC : heif_compression_AV1,
                                               &enc));
        if (heic)
            OK(heif_encoder_set_parameter(enc, "x265:pools", "none"));
        if (strict)
            OK(heif_encoder_set_parameter(enc, "libheif-rs:preserve-capture", "true"));
        heif_image_handle *h = NULL;
        heif_error status = heif_context_encode_image(ctx, im, enc, NULL, &h);
        if (strict) {
            assert(status.code == heif_error_Unsupported_feature && !h &&
                   heif_context_get_number_of_top_level_images(ctx) == 0);
            printf("%d/%d\n", status.code, status.subcode);
        } else {
            OK(status);
            if (create_source) {
                const uint32_t id = heif_image_handle_get_item_id(h);
                uint32_t intr[] = {0xc0c01, 5120, 2048, 1536, 6144, atoi(argv[4]) ? 2048 : 0};
                uint32_t pose[] = {47, 21, -5, -13, 0x0800f000, 0x10000000, 0x00050000};
                uint32_t crop[] = {64, 1, 64, 1, -4, 1, 8, 1};
                const uint8_t turn = atoi(argv[5]);
                words(ctx, id, TAG("cmin"), intr, 6);
                for (int j = 0; j < 7; j++)
                    pose[j] = htonl(pose[j]);
                add(ctx, id, TAG("cmex"), pose, 26);
                words(ctx, id, TAG("clap"), crop, 8);
                add(ctx, id, TAG("irot"), &turn, 1);
            }
            OK(heif_context_write_to_file(ctx, argv[argc - 1]));
            heif_image_handle_release(h);
        }
        heif_encoder_release(enc);
        heif_context_free(ctx);
        heif_image_release(im);
    }
    heif_deinit();
    return 0;
}
