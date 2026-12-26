// SPDX-License-Identifier: LGPL-3.0-or-later
#include "encode.h"

struct Sink {
    heif_context *owner;
    const char *path;
    int mode, calls;
};

static heif_error receive(heif_context *ctx, const void *data, size_t size, void *userdata) {
    struct Sink *sink = userdata;
    assert(ctx == sink->owner && size > 0 && data != NULL);
    sink->calls++;
    if (!sink->mode) return verify_bytes(sink->path, data, size);
    heif_error failed = sink_error();
    if (sink->mode == 2) failed.message = NULL;
    return failed;
}

static void write_outputs(heif_context *ctx, const char *path) {
    heif_writer writer = {0, receive};
    struct Sink sink = {ctx, path, 1, 0};
    heif_error e = heif_context_write(ctx, &writer, &sink);
    assert(e.code == heif_error_Usage_error && e.subcode == heif_suberror_Unsupported_writer_version);
    writer.writer_api_version = 1;
    e = heif_context_write(ctx, NULL, &sink);
    assert(e.code == heif_error_Usage_error && e.subcode == heif_suberror_Null_pointer_argument);
    assert(sink.calls == 0);
    e = heif_context_write(ctx, &writer, &sink);
    assert(e.code == sink_error().code && e.subcode == sink_error().subcode);
    assert(e.message && !strcmp(e.message, sink_error().message) && sink.calls == 1);
    sink.mode = 2;
    e = heif_context_write(ctx, &writer, &sink);
    assert(e.code == heif_error_Usage_error && e.subcode == heif_suberror_Null_pointer_argument);
    assert(sink.calls == 2);
    e = heif_context_write_to_file(ctx, ".");
    assert(e.code == heif_error_Encoding_error && e.subcode == heif_suberror_Cannot_write_output_data);
    struct stat device;
    if (stat("/dev/full", &device) == 0 && S_ISCHR(device.st_mode)) {
        e = heif_context_write_to_file(ctx, "/dev/full");
        assert(e.code == heif_error_Encoding_error && e.subcode == heif_suberror_Cannot_write_output_data);
    }
    checked(heif_context_write_to_file(ctx, path));
    sink.mode = 0;
    e = heif_context_write(ctx, &writer, &sink);
    checked(e);
    assert(e.message && !strcmp(e.message, "Success") && sink.calls == 3);
}

static void option_contract(void) {
    heif_encoding_options *o = heif_encoding_options_alloc();
    assert(o && o->version == 8 && o->save_alpha_channel == 1 && o->prefer_uncC_short_form == 1);
    assert(!o->macOS_compatibility_workaround && !o->save_two_colr_boxes_when_ICC_and_nclx_available);
    assert(!o->macOS_compatibility_workaround_no_nclx_profile && o->image_orientation == heif_orientation_normal);
    assert(!o->output_nclx_profile && !o->unci_parameters && o->color_conversion_options.version == 1);
    assert(o->color_conversion_options.preferred_chroma_downsampling_algorithm == heif_chroma_downsampling_average);
    assert(o->color_conversion_options.preferred_chroma_upsampling_algorithm == heif_chroma_upsampling_bilinear);
    assert(!o->color_conversion_options.only_use_preferred_chroma_algorithm);
    heif_color_profile_nclx n = {0};
    for (int a = 0; a <= 9; ++a) for (int b = 0; b <= 9; ++b) {
        heif_encoding_options src = *o, dest = {0};
        dest.version = a;
        src.version = b;
        src.macOS_compatibility_workaround = 1;
        src.save_two_colr_boxes_when_ICC_and_nclx_available = 1;
        src.output_nclx_profile = &n;
        src.macOS_compatibility_workaround_no_nclx_profile = 1;
        src.image_orientation = heif_orientation_rotate_90_cw;
        src.color_conversion_options.only_use_preferred_chroma_algorithm = 1;
        src.unci_parameters = (const heif_unci_image_parameters*)o; // opaque identity only
        heif_encoding_options_copy(&dest, &src);
        heif_encoding_options_copy(&dest, NULL);
        int v = a < b ? a : b;
        if (v > 8) v = 0;
        assert(dest.version == a && dest.save_alpha_channel == (v >= 1));
        assert(dest.macOS_compatibility_workaround == (v >= 2));
        assert(dest.save_two_colr_boxes_when_ICC_and_nclx_available == (v >= 3));
        assert(dest.output_nclx_profile == (v >= 4 ? &n : NULL));
        assert(dest.macOS_compatibility_workaround_no_nclx_profile == (v >= 4));
        assert(dest.image_orientation == (v >= 5 ? src.image_orientation : 0));
        assert(dest.color_conversion_options.only_use_preferred_chroma_algorithm == (v >= 6));
        assert(dest.prefer_uncC_short_form == (v >= 7));
        assert(dest.unci_parameters == (v >= 8 ? src.unci_parameters : NULL));
    }
    heif_encoding_options_free(o);
}

static heif_image *make_image(struct Frame f, const char *path) {
    heif_image *image = NULL;
    checked(heif_image_create(f.width, f.height, f.space, f.chroma, &image));
    FILE *file = path ? fopen(path, "rb") : NULL;
    assert(!path || file);
    for (int p = 0; p < plane_count(f); p++) {
        struct Layout plane = layout(f, p);
        checked(heif_image_add_plane(image, plane.channel, plane.width, plane.height, f.depth));
        size_t stride = 0;
        uint8_t *bytes = heif_image_get_plane2(image, plane.channel, &stride);
        assert(bytes && stride >= plane.row);
        for (int y = 0; y < plane.height; ++y) {
            if (file) assert(fread(bytes + y * stride, 1, plane.row, file) == plane.row);
            else memset(bytes + y * stride, 64, plane.row);
        }
    }
    if (file) {
        assert(fgetc(file) == EOF && !ferror(file));
        assert(!fclose(file));
    }
    return image;
}

static void encode(heif_context *ctx, struct Job j) {
    option_contract();
    int hevc = j.codec == heif_compression_HEVC;
    const heif_encoder_descriptor *descriptor = NULL;
    assert(heif_get_encoder_descriptors(j.codec, hevc ? "x265" : "aom", &descriptor, 1) == 1);
    heif_encoder *encoder = NULL;
    checked(heif_context_get_encoder(ctx, descriptor, &encoder));
    if (j.quality < 0) checked(heif_encoder_set_lossless(encoder, 1));
    else checked(heif_encoder_set_lossy_quality(encoder, j.quality));
    checked(heif_encoder_set_parameter_string(encoder, "chroma", identity(j) ? "444" : "420"));
    if (hevc) {
        checked(heif_encoder_set_parameter_string(encoder, "preset", "fast"));
        checked(heif_encoder_set_parameter_string(encoder, "x265:frame-threads", "1"));
        checked(heif_encoder_set_parameter_string(encoder, "x265:pools", "none"));
    } else {
        checked(heif_encoder_set_parameter_integer(encoder, "speed", 6));
        checked(heif_encoder_set_parameter_integer(encoder, "threads", 1));
    }
    heif_image_handle *old = NULL;
    if (j.pair) {
        heif_image *first = make_image(first_image(j), NULL);
        checked(heif_context_encode_image(ctx, first, encoder, NULL, NULL));
        heif_image_release(first);
        checked(heif_context_get_primary_image_handle(ctx, &old));
        assert(heif_image_handle_is_primary_image(old));
    }
    heif_image *image = make_image(j.frame, j.input);
    heif_encoding_options *o = heif_encoding_options_alloc();
    heif_color_profile_nclx *n = profile(j, o);
    if (j.frame.space == heif_colorspace_YCbCr) checked(heif_image_set_nclx_color_profile(image, n));
    heif_image_handle *h = NULL;
    checked(heif_context_encode_image(ctx, image, encoder, o, &h));
    assert(h);
    if (j.pair) {
        assert(heif_image_handle_is_primary_image(old) && !heif_image_handle_is_primary_image(h));
        checked(heif_context_set_primary_image(ctx, h));
        assert(!heif_image_handle_is_primary_image(old) && heif_image_handle_is_primary_image(h));
        checked(heif_context_set_primary_image(ctx, old));
        assert(heif_image_handle_is_primary_image(old) && !heif_image_handle_is_primary_image(h));
        checked(heif_context_set_primary_image(ctx, h));
        heif_image_handle_release(old);
    }
    heif_image_handle_release(h);
    heif_encoding_options_free(o);
    if (n) heif_nclx_color_profile_free(n);
    heif_encoder_release(encoder);
    heif_image_release(image);
    write_outputs(ctx, j.output);
}

static void decode(heif_context *ctx, struct Job j) {
    struct Frame f = j.frame;
    checked(heif_context_read_from_file(ctx, j.input, NULL));
    if (j.pair) {
        heif_item_id ids[2], primary;
        assert(heif_context_get_number_of_top_level_images(ctx) == 2);
        assert(heif_context_get_list_of_top_level_image_IDs(ctx, ids, 2) == 2);
        checked(heif_context_get_primary_image_ID(ctx, &primary));
        assert(primary == ids[1]);
        heif_image_handle *first = NULL;
        checked(heif_context_get_image_handle(ctx, ids[0], &first));
        assert(heif_image_handle_get_width(first) == first_image(j).width);
        assert(heif_image_handle_get_height(first) == first_image(j).height);
        heif_image_handle_release(first);
    }
    heif_image_handle *h = NULL;
    checked(heif_context_get_primary_image_handle(ctx, &h));
    assert(heif_image_handle_get_width(h) == f.width && heif_image_handle_get_height(h) == f.height);
    assert(!!heif_image_handle_has_alpha_channel(h) == (f.components == 4));
    heif_image *im = NULL;
    checked(heif_decode_image(h, &im, f.space, f.chroma, NULL));
    heif_image_handle_release(h);
    FILE *file = fopen(j.output, "wb");
    assert(file);
    for (int p = 0; p < plane_count(f); ++p) {
        struct Layout plane = layout(f, p);
        assert(heif_image_get_bits_per_pixel_range(im, plane.channel) == f.depth);
        assert(heif_image_get_width(im, plane.channel) == plane.width);
        assert(heif_image_get_height(im, plane.channel) == plane.height);
        size_t stride = 0;
        const uint8_t *bytes = heif_image_get_plane_readonly2(im, plane.channel, &stride);
        assert(bytes && stride >= plane.row);
        for (int y = 0; y < plane.height; ++y)
            assert(fwrite(bytes + y * stride, 1, plane.row, file) == plane.row);
    }
    assert(!fclose(file));
    heif_image_release(im);
}

int main(int argc, char **argv) {
    struct Job job = parse_job(argc, argv);
    checked(heif_init(NULL));
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    if (job.encode) encode(ctx, job);
    else decode(ctx, job);
    heif_context_free(ctx);
    heif_deinit();
    return 0;
}
