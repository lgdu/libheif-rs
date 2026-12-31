// SPDX-License-Identifier: LGPL-3.0-or-later
// One executable compiled by Clang, GCC and cl.exe against the original headers.
#include "../../author.h"
#include <inttypes.h>

typedef struct {
    uint8_t bytes[65536];
    size_t used, position, writes;
} Buffer;

static int64_t buffer_tell(void *user) { return (int64_t)((Buffer*)user)->position; }
static int read_bytes(void *dest, size_t size, void *user) {
    Buffer *b = user;
    if (size > b->used - b->position) return 1;
    memcpy(dest, b->bytes + b->position, size);
    b->position += size;
    return 0;
}
static int buffer_seek(int64_t pos, void *user) {
    Buffer *b = user;
    if (pos < 0 || (uint64_t)pos > b->used) return 1;
    b->position = (size_t)pos;
    return 0;
}
static heif_reader_grow_status wait_size(int64_t size, void *user) {
    return size >= 0 && (uint64_t)size <= ((Buffer*)user)->used
        ? heif_reader_grow_status_size_reached : heif_reader_grow_status_size_beyond_eof;
}
static heif_error append(heif_context *ctx, const void *chunk, size_t size, void *user) {
    Buffer *b = user;
    assert(ctx && chunk && size <= sizeof(b->bytes) - b->used);
    memcpy(b->bytes + b->used, chunk, size);
    b->used += size;
    ++b->writes;
    return heif_error_success;
}

static void encode(Buffer *b) {
    heif_context *ctx = heif_context_alloc();
    heif_encoder *enc = NULL;
    OK(heif_context_get_encoder_for_format(ctx, heif_compression_AV1, &enc));
    heif_encoding_options *src = heif_encoding_options_alloc(), *dst = heif_encoding_options_alloc();
    assert(src && dst);
    src->save_alpha_channel = 0;
    heif_encoding_options_copy(dst, src);
    heif_encoding_options_free(src);
    assert(!dst->save_alpha_channel);
    heif_image *image = NULL;
    OK(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &image));
    OK(heif_image_add_plane(image, heif_channel_interleaved, 64, 64, 8));
    int stride;
    uint8_t *p = heif_image_get_plane(image, heif_channel_interleaved, &stride);
    fill(p, stride, 64, 64, 3);
    heif_color_profile_nclx *nclx = heif_nclx_color_profile_alloc();
    assert(nclx);
    OK(heif_nclx_color_profile_set_color_primaries(nclx, 1));
    OK(heif_nclx_color_profile_set_transfer_characteristics(nclx, 13));
    OK(heif_nclx_color_profile_set_matrix_coefficients(nclx, 6));
    OK(heif_image_set_nclx_color_profile(image, nclx));
    heif_nclx_color_profile_free(nclx);
    heif_image_handle *h = NULL;
    OK(heif_context_encode_image(ctx, image, enc, dst, &h));
    heif_image_handle_release(h);
    heif_encoder_release(enc);
    heif_encoding_options_free(dst);
    heif_image_release(image);
    heif_writer writer = {.writer_api_version=1, .write=append};
    OK(heif_context_write(ctx, &writer, b));
    heif_context_free(ctx);
    assert(b->writes && b->used && !memcmp(b->bytes+4,"ftyp",4));
}

static uint64_t decode(Buffer *b, int mode) {
    heif_context *ctx = heif_context_alloc();
    const heif_security_limits *limits = heif_get_global_security_limits();
    assert(ctx && limits && heif_get_disabled_security_limits());
    OK(heif_context_set_security_limits(ctx, limits));
    heif_context_set_maximum_image_size_limit(ctx, 2048);
    heif_context_set_max_decoding_threads(ctx, 1);
    assert(heif_context_get_max_decoding_threads(ctx) == 1);
    heif_reader reader = {.reader_api_version=1, .get_position=buffer_tell, .read=read_bytes,
                          .seek=buffer_seek, .wait_for_file_size=wait_size};
    if (!mode) {
        uint8_t *copy = malloc(b->used);
        assert(copy);
        memcpy(copy, b->bytes, b->used);
        OK(heif_context_read_from_memory(ctx, copy, b->used, NULL));
        memset(copy, 0x44, b->used);
        free(copy);
    } else if (mode == 1) {
        OK(heif_context_read_from_memory_without_copy(ctx, b->bytes, b->used, NULL));
    } else {
        b->position = 0;
        OK(heif_context_read_from_reader(ctx, &reader, b, NULL));
    }
    heif_image_handle *h = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &h));
    heif_context_free(ctx);
    heif_context *alias = heif_image_handle_get_context(h);
    assert(alias && heif_context_get_number_of_top_level_images(alias) == 1);
    heif_context_free(alias);
    assert(heif_image_handle_is_primary_image(h) && !heif_image_handle_has_alpha_channel(h)
           && !heif_image_handle_is_premultiplied_alpha(h));
    assert(heif_image_handle_get_luma_bits_per_pixel(h) == 8);
    assert(heif_image_handle_get_chroma_bits_per_pixel(h) == 8);
    heif_colorspace space;
    heif_chroma layout;
    OK(heif_image_handle_get_preferred_decoding_colorspace(h, &space, &layout));
    assert(space != heif_colorspace_undefined && layout != heif_chroma_undefined);

    heif_decoding_options *src = heif_decoding_options_alloc(), *dst = heif_decoding_options_alloc();
    assert(src && dst);
    heif_color_conversion_options_set_defaults(&src->color_conversion_options);
    src->strict_decoding = 1;
    heif_decoding_options_copy(dst, src);
    heif_decoding_options_free(src);
    assert(dst->strict_decoding);
    heif_color_conversion_options_ext *a = heif_color_conversion_options_ext_alloc();
    heif_color_conversion_options_ext *d = heif_color_conversion_options_ext_alloc();
    assert(a && d);
    a->background_red = 1234;
    heif_color_conversion_options_ext_copy(d, a);
    heif_color_conversion_options_ext_free(a);
    assert(d->background_red == 1234);
    dst->color_conversion_options_ext = d;
    heif_image *img = NULL;
    OK(heif_decode_image(h, &img, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, dst));
    heif_image_handle_release(h);
    heif_decoding_options_free(dst);
    heif_color_conversion_options_ext_free(d);
    heif_error e = {heif_error_Invalid_input, heif_suberror_Invalid_box_size, "borrowed"};
    int count = heif_image_get_decoding_warnings(img, 0, NULL, 0);
    heif_image_add_decoding_warning(img, e);
    heif_error last;
    assert(heif_image_get_decoding_warnings(img, count, &last, 1) == 1);
    assert(last.code == e.code && last.subcode == e.subcode && last.message);
    int stride;
    const uint8_t *p = heif_image_get_plane_readonly(img, heif_channel_interleaved, &stride);
    assert(p && stride >= 256 && heif_image_get_primary_width(img) == 64
           && heif_image_get_primary_height(img) == 64);
    uint64_t hash = UINT64_C(14695981039346656037);
    for (int y = 0; y < 64; ++y)
        for (int x = 0; x < 256; ++x) hash = (hash ^ p[y*stride+x])*UINT64_C(1099511628211);
    heif_image_release(img);
    return hash;
}

static void roundtrip(Buffer *b) {
    uint64_t hash = decode(b, 0);
    assert(hash == decode(b, 1));
    assert(hash == decode(b, 2));
    printf("rgba %016" PRIx64 "\n", hash);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    init(argv[1]);
    assert(heif_error_success.code == 0 && heif_error_success.subcode == 0);
    assert(!strcmp(heif_error_success.message, "Success"));
    assert(heif_get_version_number_major() == 1 && heif_get_version_number_minor() == 23
           && heif_get_version_number_maintenance() == 7);
    assert(heif_get_version_number() == LIBHEIF_NUMERIC_VERSION && heif_get_version());
    assert(heif_have_decoder_for_format(heif_compression_AV1));
    assert(heif_have_decoder_for_format(heif_compression_HEVC));
    assert(heif_orientation_concat(heif_orientation_rotate_90_cw, heif_orientation_rotate_90_cw)
           == heif_orientation_rotate_180);
    Buffer b = {0};
    encode(&b);
    roundtrip(&b);
    for (int i = 2; i < 4; ++i) {
        FILE *f = fopen(argv[i],"rb");
        assert(f);
        b.used = fread(b.bytes, 1, sizeof(b.bytes), f);
        assert(b.used && feof(f) && !ferror(f) && !fclose(f));
        roundtrip(&b);
    }
    heif_deinit();
    return 0;
}
