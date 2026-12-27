// SPDX-License-Identifier: LGPL-3.0-or-later
// Build with the upstream headers as both C11 and C++17.
#include "author.h"
#ifdef __cplusplus
#include <libheif/heif_cxx.h>
#endif

static const char *text(const char *s) { return s ? s : "-"; }

static unsigned digest(unsigned v, const uint8_t *p, size_t n) {
    while (n--)
        v = (v ^ *p++) * 16777619u;
    return v;
}

static void observe(const char *label, heif_image *im, heif_channel ch) {
    assert(heif_image_has_channel(im, ch));
    int w = heif_image_get_width(im, ch), h = heif_image_get_height(im, ch);
    int bits = heif_image_get_bits_per_pixel(im, ch);
    int range = heif_image_get_bits_per_pixel_range(im, ch);
    int stride;
    size_t step;
    const uint8_t *p = heif_image_get_plane_readonly(im, ch, &stride);
    const uint8_t *q = heif_image_get_plane_readonly2(im, ch, &step);
    assert(p && p == q && w > 0 && h > 0 && stride >= w*bits/8 && step == (size_t)stride);
    unsigned sum = 2166136261u;
    for (int i = 0; i < h; i++)
        sum = digest(sum, p + i*step, (size_t)w*bits/8);
    uint32_t a, b;
    heif_image_get_pixel_aspect_ratio(im, &a, &b);
    printf("%s %d %dx%d %d/%d %u/%u %d %08x\n", label, ch, w, h, bits, range, a, b,
           heif_image_get_decoding_warnings(im, 0, NULL, 0), sum);
}

static void direct(void) {
    for (int bits = 8; bits <= 12; bits += 2) {
        heif_image *im = NULL;
        OK(heif_image_create(57, 39, heif_colorspace_YCbCr, heif_chroma_420, &im));
        const heif_channel channels[] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha};
        uint8_t *first = NULL;
        for (int i = 0; i < 4; i++) {
            heif_channel ch = channels[i];
            int w = (i == 1 || i == 2) ? 29 : 57, h = w == 29 ? 20 : 39;
            OK(heif_image_add_plane_safe(im, ch, w, h, bits, heif_get_global_security_limits()));
            size_t stride;
            uint8_t *p = heif_image_get_plane2(im, ch, &stride);
            assert(p);
            if (!i)
                first = p;
            for (int y = 0; y < h; y++)
                for (int x = 0; x < w; x++) {
                    uint16_t value = (uint16_t)((5*x + 13*y + 17*i) & ((1u << bits) - 1));
                    if (bits == 8)
                        p[y*stride + x] = (uint8_t)value;
                    else
                        memcpy(p + y*stride + 2*x, &value, sizeof value);
                }
        }
        size_t stride;
        assert(first == heif_image_get_plane_readonly2(im, channels[0], &stride));
        heif_image_set_pixel_aspect_ratio(im, 11, 9);
        heif_error warning = {heif_error_Invalid_input, heif_suberror_End_of_data, "test"};
        heif_image_add_decoding_warning(im, warning);
        warning.subcode = heif_suberror_Invalid_box_size;
        heif_image_add_decoding_warning(im, warning);
        heif_error readback;
        assert(heif_image_get_decoding_warnings(im, 1, &readback, 1) == 1);
        assert(readback.code == warning.code && readback.subcode == warning.subcode);
        assert(!heif_image_get_decoding_warnings(im, 2, &readback, 1));
        OK(heif_image_extend_padding_to_size(im, 78, 54));
        heif_image *slice = NULL, *scaled = NULL;
        OK(heif_image_extract_area(im, 4, 6, 33, 25, NULL, &slice));
        OK(heif_image_scale_image(im, &scaled, 31, 27, NULL));
        OK(heif_image_crop(im, 4, 20, 6, 8));
        for (int i = 0; i < 4; i++)
            observe("crop", im, channels[i]);
        heif_image_release(im);
        for (int i = 0; i < 4; i++) {
            observe("slice", slice, channels[i]);
            observe("scale", scaled, channels[i]);
        }
        heif_image_release(scaled);
        OK(heif_image_extend_to_size_fill_with_zero(slice, 42, 30));
        for (int i = 0; i < 4; i++)
            observe("extend", slice, channels[i]);
        heif_image_release(slice);
    }
}

static heif_image *picture(int size, int alpha) {
    heif_image *im = NULL;
    OK(heif_image_create(size, size, heif_colorspace_RGB,
                         alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB, &im));
    OK(heif_image_add_plane(im, heif_channel_interleaved, size, size, 8));
    size_t stride;
    uint8_t *p = heif_image_get_plane2(im, heif_channel_interleaved, &stride);
    fill(p, stride, size, size, alpha ? 4 : 3);
    return im;
}

static heif_error forbidden(heif_context *c, const void *data, size_t n, void *user) {
    (void)c;
    (void)data;
    (void)n;
    (void)user;
    abort();
}

static void before_image(void) {
    // Item and local property IDs must not shift when the first picture arrives.
    heif_context *c = heif_context_alloc();
    heif_item_id first, second;
    OK(heif_context_add_mime_item(c, "text/plain", heif_metadata_compression_off,
                                  blob, sizeof blob, &first));
    OK(heif_context_add_uri_item(c, uri, blob, sizeof blob, &second));
    assert(first == 1 && second == 2);
    heif_property_id p, q;
    OK(heif_item_add_raw_property(c, second, TAG("prop"), NULL, blob, 3, 0, &q));
    OK(heif_item_add_raw_property(c, first, TAG("prop"), NULL, blob, 4, 0, &p));
    assert(p == 1 && q == 1);
    heif_writer writer = {1, forbidden};
    heif_error e = heif_context_write(c, &writer, NULL);
    assert(e.code == heif_error_Usage_error && !e.subcode);
    for (int phase = 0; phase < 2; ++phase) {
        assert(heif_context_get_number_of_items(c) == 2 + phase);
        assert(!strcmp(heif_item_get_mime_item_content_type(c, first), "text/plain"));
        assert(!strcmp(heif_item_get_uri_item_uri_type(c, second), uri));
        size_t size = 0;
        OK(heif_item_get_property_raw_size(c, first, p, &size));
        assert(size == 4);
        OK(heif_item_get_property_raw_size(c, second, q, &size));
        assert(size == 3);
        uint8_t *bytes = NULL;
        OK(heif_item_get_item_data(c, first, NULL, &bytes, &size));
        assert(size == sizeof blob && !memcmp(bytes, blob, size));
        heif_release_item_data(c, &bytes);
        printf("staged %d %u %u %u %u %zu\n", phase, first, second, p, q, size);
        if (!phase) {
            heif_encoder *enc = NULL;
            OK(heif_context_get_encoder_for_format(c, heif_compression_AV1, &enc));
            heif_image *im = picture(64, 0);
            heif_image_handle *h = NULL;
            OK(heif_context_encode_image(c, im, enc, NULL, &h));
            assert(heif_image_handle_get_item_id(h) == 3);
            heif_image_handle_release(h);
            heif_image_release(im);
            heif_encoder_release(enc);
        }
    }
    heif_context_free(c);
}

static void component_ids(heif_image_handle *h) {
    const char *name = heif_image_handle_get_gimi_content_id(h);
    int n = heif_image_handle_has_gimi_component_content_ids(h);
    printf("name %s %d", text(name), n);
    if (name)
        heif_string_release(name);
    for (int i = 0; i <= n; ++i) {
        const char *id = heif_image_handle_get_gimi_component_content_id(h, i);
        printf(" [%s]", text(id));
        if (id)
            heif_string_release(id);
    }
    puts("");
}

static void write_file(const char *path, int avif) {
    heif_context *c = heif_context_alloc();
    heif_encoder *enc[2] = {NULL, NULL};
    OK(heif_context_get_encoder_for_format(c, heif_compression_HEVC, &enc[0]));
    OK(heif_context_get_encoder_for_format(c, heif_compression_AV1, &enc[1]));
    OK(heif_encoder_set_parameter(enc[1], "speed", "6"));
    OK(heif_encoder_set_parameter(enc[1], "threads", "1"));
    heif_image *im = picture(96, 1), *small = picture(48, 0);
    heif_image_handle *master = NULL;
    OK(heif_context_encode_image(c, im, enc[avif], NULL, &master));
    heif_item_id parent = heif_image_handle_get_item_id(master);
    heif_image_handle_set_pixel_aspect_ratio(master, 12, 11);
    heif_image_handle_set_gimi_content_id(master, "primary");
    heif_image_handle_set_gimi_component_content_id(master, 2, "blue");
    heif_image_handle_set_gimi_component_content_id(master, 0, "red");
    heif_image_handle_set_gimi_component_content_id(master, 2, "blue-v2");
    heif_image_handle_set_gimi_component_content_id(master, 3, NULL);
    component_ids(master);
    heif_image_handle *thumb = NULL;
    OK(heif_context_encode_thumbnail(c, im, master, enc[avif], NULL, 64, &thumb));
    assert(thumb);
    heif_image_handle_release(thumb);
    heif_item_id ids[3];
    for (int i = 0; i < 3; ++i) {
        heif_image_handle *child = NULL;
        OK(heif_context_encode_image(c, small, enc[!avif], NULL, &child));
        ids[i] = heif_image_handle_get_item_id(child);
        if (i == 0)
            OK(heif_context_assign_thumbnail(c, child, master));
        else
            auxiliary(c, ids[i], parent, !avif, i == 2);
        heif_image_handle_release(child);
    }
    uint8_t cmpd[] = {0,0,0,3, 0,4, 128,1,'u','r','n',':','x',0, 128,2,0};
    OK(heif_item_add_raw_property(c, ids[1], TAG("cmpd"), NULL, cmpd, sizeof cmpd, 0, NULL));
    uint8_t unc[] = {1,0,0,0, 'a','b','g','r'};
    OK(heif_item_add_raw_property(c, ids[2], TAG("uncC"), NULL, unc, sizeof unc, 0, NULL));
    heif_image_handle_release(master);
    heif_image_release(im);
    heif_item_id id = 0;
    OK(heif_context_add_item(c, "P137", blob, sizeof blob, &id));
    OK(heif_item_set_item_name(c, id, "first"));
    OK(heif_item_set_item_name(c, id, "关系"));
    OK(heif_item_set_property_extended_language(c, id, "zh-Hans", NULL));
    OK(heif_context_add_item_references(c, TAG("rels"), id, ids, 3));
    OK(heif_context_add_item_reference(c, TAG("base"), id, parent));
    OK(heif_context_add_mime_item(c, "text/plain", heif_metadata_compression_off, xmp, sizeof xmp-1, &id));
    const uint8_t compressed[] = {0x4b,0x4c,0x4a,0x06,0x00};
    OK(heif_context_add_precompressed_mime_item(c, "text/plain", "deflate", compressed,
                                                sizeof compressed, &id));
    OK(heif_context_add_uri_item(c, uri, blob, sizeof blob, &id));
    OK(heif_context_encode_image(c, small, enc[!avif], NULL, NULL));
    heif_item_id layer[2];
    heif_image *tile = picture(64, 0);
    for (int i = 0; i < 2; i++) {
        heif_color_profile_nclx *profile = heif_nclx_color_profile_alloc();
        assert(profile);
        OK(heif_nclx_color_profile_set_color_primaries(profile, i ? 12 : 1));
        OK(heif_nclx_color_profile_set_transfer_characteristics(profile, 13));
        OK(heif_nclx_color_profile_set_matrix_coefficients(profile, i ? 1 : 6));
        profile->full_range_flag = 1;
        heif_encoding_options *opt = heif_encoding_options_alloc();
        opt->output_nclx_profile = profile;
        heif_image_handle *h = NULL;
        OK(heif_context_encode_image(c, tile, enc[avif], opt, &h));
        layer[i] = heif_image_handle_get_item_id(h);
        heif_image_handle_release(h);
        heif_encoding_options_free(opt);
        heif_nclx_color_profile_free(profile);
    }
    heif_image_release(tile);
    int32_t offsets[] = {0, 0, 24, 0};
    heif_image_handle *canvas = NULL;
    OK(heif_context_add_overlay_image(c, 88, 64, 2, layer, offsets, NULL, &canvas));
    assert(heif_image_handle_get_item_id(canvas) == 15);
    heif_image_handle_release(canvas);
    heif_image_release(small);
    heif_encoder_release(enc[0]);
    heif_encoder_release(enc[1]);
    printf("saved %d\n", heif_context_get_number_of_items(c));
    OK(heif_context_write_to_file(c, path));
    heif_context_free(c);
}
static void items(heif_context *c) {
    heif_item_id ids[16] = {0};
    int count = heif_context_get_number_of_items(c);
    assert(count == 15);
    assert(heif_context_get_list_of_item_IDs(c, ids, 1) == 1 && ids[1] == 0);
    assert(heif_context_get_list_of_item_IDs(c, ids, 16) == count);
    for (int i = 0; i < count; ++i) {
        heif_item_id id = ids[i];
        uint32_t kind = heif_item_get_item_type(c, id);
        printf("item %u %08x %d [%s] [%s] [%s] [%s]\n", id, kind, heif_item_is_item_hidden(c, id),
               text(heif_item_get_item_name(c, id)), text(heif_item_get_mime_item_content_type(c, id)),
               text(heif_item_get_mime_item_content_encoding(c, id)), text(heif_item_get_uri_item_uri_type(c, id)));
        if (kind == TAG("P137")) {
            char *lang = NULL;
            OK(heif_item_get_property_extended_language(c, id, &lang));
            assert(lang && !strcmp(lang, "zh-Hans"));
            heif_string_release(lang);
        }
        for (int j = 0; ; ++j) {
            uint32_t type;
            heif_item_id *to = NULL;
            size_t n = heif_context_get_item_references(c, id, j, &type, &to);
            if (!n)
                break;
            printf("ref %u %08x", id, type);
            for (size_t k = 0; k < n; k++)
                printf(" %u", to[k]);
            puts("");
            heif_release_item_references(c, &to);
            assert(!to);
        }
        const char *encoding = heif_item_get_mime_item_content_encoding(c, id);
        // The optional header-compression feature only affects unpacking.
        for (int k = encoding && *encoding ? 1 : 0; k < 2; k++) {
            heif_metadata_compression method = heif_metadata_compression_unknown;
            uint8_t *data = NULL;
            size_t n = 0, size = 0;
            OK(heif_item_get_item_data(c, id, k ? &method : NULL, NULL, &n));
            OK(heif_item_get_item_data(c, id, k ? &method : NULL, &data, &size));
            assert(n && n == size && data);
            printf("bytes %u %d %zu %08x\n", id, method, size, digest(2166136261u, data, size));
            heif_release_item_data(c, &data);
            assert(!data);
        }
    }
}

static void describe(heif_image_handle *h) {
    uint32_t x, y;
    int aspect = heif_image_handle_get_pixel_aspect_ratio(h, &x, &y);
    heif_colorspace cs;
    heif_chroma chroma;
    OK(heif_image_handle_get_preferred_decoding_colorspace(h, &cs, &chroma));
    printf("handle %u %dx%d %dx%d %d/%d %d/%d %d/%d %d %u:%u\n",
           heif_image_handle_get_item_id(h), heif_image_handle_get_width(h), heif_image_handle_get_height(h),
           heif_image_handle_get_ispe_width(h), heif_image_handle_get_ispe_height(h),
           heif_image_handle_has_alpha_channel(h), heif_image_handle_is_premultiplied_alpha(h),
           heif_image_handle_get_luma_bits_per_pixel(h), heif_image_handle_get_chroma_bits_per_pixel(h),
           cs, chroma, aspect, x, y);
    uint32_t n = heif_image_handle_get_number_of_cmpd_components(h);
    printf("cmpd %u", n);
    for (uint32_t j = 0; j <= n; j++) {
        const char *id = heif_image_handle_get_cmpd_component_type_uri(h, j);
        printf(" %u[%s]", heif_image_handle_get_cmpd_component_type(h, j), text(id));
        if (id)
            heif_string_release(id);
    }
    puts("");
}

static void edit(heif_context *ctx) {
    // The upstream writer refuses a context originally loaded from a file.
    // Verify its supported in-memory edits without using an output callback.
    heif_item_id targets[] = {1, 3};
    OK(heif_item_set_item_name(ctx, 10, "改名"));
    OK(heif_context_add_item_reference(ctx, TAG("cdsc"), 11, 1));
    OK(heif_context_add_item_references(ctx, TAG("test"), 11, targets, 2));
    assert(!strcmp(heif_item_get_item_name(ctx, 10), "改名"));
    assert(!strcmp(heif_item_get_mime_item_content_encoding(ctx, 10), "deflate"));
    assert(!strcmp(heif_item_get_uri_item_uri_type(ctx, 11), uri));
    for (int k = 0; k < 2; k++) {
        heif_item_id *to = NULL;
        uint32_t kind;
        size_t n = heif_context_get_item_references(ctx, 11, k, &kind, &to);
        assert(n == (size_t)k+1 && !memcmp(to, targets, n * sizeof(*to)));
        printf("edited %08x %zu\n", kind, n);
        heif_release_item_references(ctx, &to);
    }
    heif_image_handle *master = NULL, *child = NULL;
    OK(heif_context_get_primary_image_handle(ctx, &master));
    OK(heif_context_get_image_handle(ctx, 12, &child));
    OK(heif_context_assign_thumbnail(ctx, child, master));
    heif_image_handle_release(child);
    heif_image_handle_release(master);
    heif_item_id *to = NULL;
    uint32_t kind;
    assert(heif_context_get_item_references(ctx, 12, 0, &kind, &to) == 1);
    assert(kind == TAG("thmb") && *to == 1);
    heif_release_item_references(ctx, &to);
    items(ctx);
}

static void read_file(const char *path) {
    heif_context *c = NULL;
#ifdef __cplusplus
    {
        heif::Context wrapper;
        wrapper.read_from_file(path);
        auto main = wrapper.get_primary_image_handle();
        assert(main.get_width() == 96 && main.get_height() == 96);
        c = heif_image_handle_get_context(main.get_raw_image_handle());
    }
#else
    c = heif_context_alloc();
    OK(heif_context_read_from_file(c, path, NULL));
#endif
    assert(c);
    heif_image_handle *primary = NULL;
    OK(heif_context_get_primary_image_handle(c, &primary));
    heif_context *view = heif_image_handle_get_context(primary);
    assert(view);
    OK(heif_context_read_from_file(c, path, NULL));
    heif_context_free(c);
    items(view);
    for (int i = 0; i < 2; ++i) {
        heif_image_handle *layer = NULL;
        OK(heif_context_get_image_handle(view, 13+i, &layer));
        heif_color_profile_nclx *n = NULL;
        OK(heif_image_handle_get_nclx_color_profile(layer, &n));
        assert(n && n->color_primaries == (i ? 12 : 1) && n->transfer_characteristics == 13);
        assert(n->matrix_coefficients == (i ? 1 : 6) && n->full_range_flag);
        heif_nclx_color_profile_free(n);
        heif_image_handle_release(layer);
    }
    heif_image_handle *canvas = NULL;
    OK(heif_context_get_image_handle(view, 15, &canvas));
    heif_image *overlay = NULL;
    OK(heif_decode_image(canvas, &overlay, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, NULL));
    heif_image_handle_release(canvas);
    observe("overlay", overlay, heif_channel_interleaved);
    heif_image_release(overlay);
    edit(view);
    heif_context_free(view);
    describe(primary);
    component_ids(primary);
    heif_item_id ids[8];
    heif_image_handle *children[6] = {NULL};
    int n = heif_image_handle_get_number_of_thumbnails(primary);
    assert(n == 2 && heif_image_handle_get_list_of_thumbnail_IDs(primary, ids, 8) == n);
    for (int i = 0; i < n; ++i)
        OK(heif_image_handle_get_thumbnail(primary, ids[i], &children[i]));
    for (int mask = 6; mask >= 0; mask -= 2) {
        n = heif_image_handle_get_number_of_auxiliary_images(primary, mask);
        assert(n > 0 && heif_image_handle_get_list_of_auxiliary_image_IDs(primary, mask, ids, 8) == n);
        printf("filter %d", mask);
        for (int i = 0; i < n; ++i)
            printf(" %u", ids[i]);
        puts("");
    }
    assert(n == 3);
    for (int i = 0; i < n; ++i) {
        OK(heif_image_handle_get_auxiliary_image_handle(primary, ids[i], &children[2+i]));
        const char *type = NULL;
        OK(heif_image_handle_get_auxiliary_type(children[2+i], &type));
        printf("type %u %s\n", ids[i], text(type));
        heif_image_handle_release_auxiliary_type(children[2+i], &type);
        assert(!type);
    }
    assert(heif_image_handle_has_depth_image(primary));
    assert(heif_image_handle_get_number_of_depth_images(primary) == 1);
    assert(heif_image_handle_get_list_of_depth_image_IDs(primary, ids, 1) == 1);
    OK(heif_image_handle_get_depth_image_handle(primary, ids[0], &children[5]));
    const heif_depth_representation_info *info = NULL;
    assert(!heif_image_handle_get_depth_image_representation_info(primary, ids[0], &info) && !info);
    heif_image_handle_release(primary);
    for (int i = 0; i < 6; i++) {
        describe(children[i]);
        heif_decoding_options *opt = heif_decoding_options_alloc();
        opt->strict_decoding = 1;
        opt->ignore_transformations = i & 1;
        heif_image *image = NULL;
        OK(heif_decode_image(children[i], &image, heif_colorspace_RGB, heif_chroma_interleaved_RGBA, opt));
        heif_decoding_options_free(opt);
        heif_image_handle_release(children[i]);
        observe("decoded", image, heif_channel_interleaved);
        heif_image_release(image);
    }
}

int main(int argc, char **argv) {
    assert(argc == 3 || argc == 5);
    init(argv[1]);
    if (!strcmp(argv[2], "direct")) {
        direct();
        before_image();
    } else {
        assert(argc == 5);
        if (!strcmp(argv[2], "write"))
            write_file(argv[3], atoi(argv[4]));
        else {
            assert(!strcmp(argv[2], "read"));
            read_file(argv[3]);
        }
    }
    heif_deinit();
    return 0;
}
