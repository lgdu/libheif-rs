// SPDX-License-Identifier: LGPL-3.0-or-later
// Compile once against the installed headers. Neither provider needs private APIs.
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <libheif/heif.h>
#include <libheif/heif_components.h>
#include <libheif/heif_items.h>
#include <libheif/heif_metadata.h>
#include <libheif/heif_properties.h>
#include <libheif/heif_sequences.h>

#define OK(expr) do { heif_error err = (expr); if (err.code) fprintf(stderr, "%s\n", err.message); assert(!err.code); } while (0)

static void bayer(const char *path) {
    heif_context *ctx = heif_context_alloc();
    heif_image_handle *handle = NULL;
    heif_image *image = NULL;
    OK(heif_context_read_from_file(ctx, path, NULL));
    OK(heif_context_get_primary_image_handle(ctx, &handle));
    OK(heif_decode_image(handle, &image, heif_colorspace_undefined, heif_chroma_undefined, NULL));
    int c = heif_channel_filter_array;
    int bits = heif_image_get_bits_per_pixel_range(image, c);
    assert(heif_image_has_channel(image, c) && (bits == 8 || bits == 12));
    assert(heif_image_get_width(image, c) == 96 && heif_image_get_height(image, c) == 64);
    uint16_t w = 0, h = 0;
    assert(heif_image_get_bayer_pattern_size(image, 1, &w, &h) && w == 2 && h == 2);
    heif_bayer_pattern_pixel sites[4];
    OK(heif_image_get_bayer_pattern(image, 1, sites));
    int rgb[] = {4, 5, 5, 6};
    for (int i = 0; i < 4; ++i) {
        assert(heif_image_get_component_type(image, sites[i].component_id) == rgb[i]);
        assert(sites[i].component_gain == 1);
    }
    size_t stride = 0, bytes = 96 * ((bits + 7) / 8);
    const uint8_t *data = heif_image_get_plane_readonly2(image, c, &stride);
    assert(data && stride >= bytes);
    for (int y = 0; y < 64; ++y) assert(fwrite(data + y * stride, 1, bytes, stdout) == bytes);
    heif_image_release(image);
    heif_image_handle_release(handle);
    heif_context_free(ctx);
}

static void metadata(const char *path, int write) {
    static const char text[] = "<x:xmpmeta>compressed metadata cross-read</x:xmpmeta>";
    heif_context *ctx = heif_context_alloc();
    heif_image_handle *handle = NULL;
    if (write) {
        heif_encoder *enc = NULL;
        heif_image *image = NULL;
        OK(heif_context_get_encoder_for_format(ctx, heif_compression_AV1, &enc));
        OK(heif_image_create(64, 64, heif_colorspace_YCbCr, heif_chroma_420, &image));
        for (int c = 0; c < 3; ++c) {
            int size = c == 0 ? 64 : 32;
            OK(heif_image_add_plane(image, c, size, size, 8));
            int step = 0;
            uint8_t *plane = heif_image_get_plane(image, c, &step);
            assert(plane && step >= size);
            for (int i = 0; i < size; ++i) memset(plane + i * step, 128, size);
        }
        OK(heif_context_encode_image(ctx, image, enc, NULL, &handle));
        for (int method = 3; method <= 5; ++method) {
            assert(heif_metadata_compression_method_supported(method));
            if (write == 1) {
                heif_item_id id = 0;
                OK(heif_context_add_mime_item(ctx, "application/rdf+xml", method, text, sizeof(text), &id));
                OK(heif_context_add_item_reference(ctx, heif_fourcc('c','d','s','c'), id,
                                                   heif_image_handle_get_item_id(handle)));
            } else {
                OK(heif_context_add_XMP_metadata2(ctx, handle, text, sizeof(text), method));
            }
        }
        OK(heif_context_write_to_file(ctx, path));
        heif_encoder_release(enc);
        heif_image_release(image);
    } else {
        OK(heif_context_read_from_file(ctx, path, NULL));
        OK(heif_context_get_primary_image_handle(ctx, &handle));
        heif_item_id ids[4];
        assert(heif_image_handle_get_list_of_metadata_block_IDs(handle, "mime", ids, 4) == 3);
        unsigned found = 0;
        for (int k = 0; k < 3; ++k) {
            char decoded[sizeof(text)];
            assert(heif_image_handle_get_metadata_size(handle, ids[k]) == sizeof(text));
            OK(heif_image_handle_get_metadata(handle, ids[k], decoded));
            assert(!memcmp(decoded, text, sizeof(text)));
            enum heif_metadata_compression method;
            size_t len = 0;
            uint8_t *raw = NULL;
            OK(heif_item_get_item_data(ctx, ids[k], &method, &raw, &len));
            assert(method >= 3 && method <= 5 && raw && len);
            found |= 1u << method;
            heif_release_item_data(ctx, &raw);
            OK(heif_item_get_item_data(ctx, ids[k], NULL, &raw, &len));
            assert(len == sizeof(text) && !memcmp(raw, text, len));
            heif_release_item_data(ctx, &raw);
        }
        assert(found == 56);
    }
    heif_image_handle_release(handle);
    heif_context_free(ctx);
}

static void component_ids(const char *path) {
    heif_context *ctx = heif_context_alloc();
    heif_image_handle *handle = NULL;
    OK(heif_context_read_from_file(ctx, path, NULL));
    OK(heif_context_get_primary_image_handle(ctx, &handle));
    assert(heif_image_handle_has_gimi_component_content_ids(handle) == 3);
    const char *ids[3];
    for (int k = 0; k < 3; ++k) {
        ids[k] = heif_image_handle_get_gimi_component_content_id(handle, k);
        assert(ids[k] && strlen(ids[k]) == 45 && !strncmp(ids[k], "urn:uuid:", 9));
        for (int j = 0; j < k; ++j) assert(strcmp(ids[j], ids[k]));
    }
    for (int k = 0; k < 3; ++k) heif_string_release(ids[k]);
    heif_image_handle_release(handle);
    heif_context_free(ctx);
}

static void attachments(const char *path) {
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, path, NULL));
    heif_item_id ids[8];
    int n = heif_context_get_list_of_item_IDs(ctx, ids, 8), mask = 0;
    for (int k = 0; k < n; ++k) {
        if (heif_item_get_item_type(ctx, ids[k]) != heif_item_type_mime) continue;
        const char *mime = heif_item_get_mime_item_content_type(ctx, ids[k]);
        uint8_t *data = NULL;
        size_t length = 0;
        OK(heif_item_get_item_data(ctx, ids[k], NULL, &data, &length));
        const char *expected;
        if (!strcmp(mime, "text/plain")) {
            assert(!strcmp(heif_item_get_item_name(ctx, ids[k]), "caption"));
            expected = "metadata from HEIF\n";
            mask |= 1;
        } else {
            assert(!strcmp(mime, "text/turtle"));
            expected = "<urn:photo> <urn:ref> <urn:test> .\n";
            mask |= 2;
        }
        assert(length == strlen(expected) && !memcmp(data, expected, length));
        heif_release_item_data(ctx, &data);
    }
    assert(mask == 3);
    heif_context_free(ctx);
}

static void track(const char *path) {
    heif_context *ctx = heif_context_alloc();
    OK(heif_context_read_from_file(ctx, path, NULL));
    assert(heif_context_number_of_sequence_tracks(ctx) == 2);
    uint32_t ids[2];
    heif_context_get_track_ids(ctx, ids);
    int found = 0;
    for (int k = 0; k < 2; ++k) {
        heif_track *t = heif_context_get_track(ctx, ids[k]);
        if (heif_track_get_track_handler_type(t) == heif_track_type_metadata) {
            const char *uri = NULL;
            OK(heif_track_get_urim_sample_entry_uri_of_first_cluster(t, &uri));
            assert(!strcmp(uri, "urn:sample") && heif_track_get_timescale(t) == 1000);
            heif_string_release(uri);
            uint32_t ref = heif_fourcc('c','d','s','c'), target = 0;
            assert(heif_track_get_number_of_track_reference_of_type(t, ref) == 1);
            assert(heif_track_get_references_from_track(t, ref, &target) == 1 && target == ids[1-k]);
            for (int i = 0; i < 2; ++i) {
                heif_raw_sequence_sample *sample = NULL;
                OK(heif_track_get_next_raw_sequence_sample(t, &sample));
                size_t length = 0;
                const uint8_t *data = heif_raw_sequence_sample_get_data(sample, &length);
                assert(length == 4 && heif_raw_sequence_sample_get_duration(sample) == (i ? 1u : 40u));
                for (int j = 0; j < 4; ++j) assert(data[j] == i * 4 + j + 1);
                heif_raw_sequence_sample_release(sample);
            }
            ++found;
        }
        heif_track_release(t);
    }
    assert(found == 1);
    heif_context_free(ctx);
}

static void plugins(const char *path) {
    const char *const *dirs = heif_get_plugin_directories();
    assert(dirs);
    int n = -1;
    const heif_plugin_info *plugin = NULL;
    if (!strcmp(path, "disabled")) {
        assert(!dirs[0]);
        heif_error err = heif_load_plugin("missing.so", &plugin);
        assert(err.code == heif_error_Unsupported_feature && !err.subcode);
        err = heif_load_plugins(".", NULL, &n, 0);
        assert(err.code == heif_error_Unsupported_feature && !err.subcode && n == 0);
        assert(heif_unload_plugin(NULL).code == heif_error_Unsupported_feature);
    } else {
        assert(dirs[0] && !strcmp(dirs[0], path) && !dirs[1]);
        const heif_decoder_descriptor *list[16];
        int count = heif_get_decoder_descriptors(heif_compression_AV1, list, 16);
        int found = 0;
        for (int k = 0; k < count; ++k)
            found += !strcmp(heif_decoder_descriptor_get_id_name(list[k]), "aom");
        assert(found == 1); // auto-discovery, before any explicit load
        const heif_plugin_info *modules[8];
        OK(heif_load_plugins(path, modules, &n, 8));
        assert(n == 5);
        for (int i = 0; i < n; ++i) {
            OK(heif_unload_plugin(modules[i]));
        }
    }
    heif_free_plugin_directories(dirs);
}

int main(int argc, char **argv) {
    assert(argc == 3 && !strcmp(heif_get_version(), "1.23.7"));
    OK(heif_init(NULL));
    if (!strcmp(argv[1], "bayer")) bayer(argv[2]);
    else if (!strcmp(argv[1], "plugins")) plugins(argv[2]);
    else if (!strcmp(argv[1], "write")) metadata(argv[2], 1);
    else if (!strcmp(argv[1], "xmp")) metadata(argv[2], 2);
    else if (!strcmp(argv[1], "read")) metadata(argv[2], 0);
    else if (!strcmp(argv[1], "attachments")) attachments(argv[2]);
    else if (!strcmp(argv[1], "track")) track(argv[2]);
    else if (!strcmp(argv[1], "components")) component_ids(argv[2]);
    else return 2;
    heif_deinit();
    return 0;
}
