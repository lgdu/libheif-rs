// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise the original inline wrapper, including the writer trampoline.
#include "encode.h"
#include <libheif/heif_cxx.h>
#include <memory>

class Sink final : public heif::Context::Writer {
public:
    int calls = 0;
    const char* path = nullptr;
    heif_error write(const void* data, size_t size) override {
        assert(data && size);
        ++calls;
        return path ? verify_bytes(path, data, size) : sink_error();
    }
};

static heif::Image make_image(Frame frame, const char* path) {
    heif::Image image;
    image.create(frame.width, frame.height, frame.space, frame.chroma);
    FILE* file = path ? fopen(path, "rb") : nullptr;
    assert(!path || file);
    for (int p = 0; p < plane_count(frame); ++p) {
        auto plane = layout(frame, p);
        image.add_plane(plane.channel, plane.width, plane.height, frame.depth);
        size_t stride = 0;
        auto bytes = image.get_plane2(plane.channel, &stride);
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

static void encode(Job j) {
    heif::Context ctx;
    {
        heif::Encoder encoder(j.codec);
        if (j.quality < 0) encoder.set_lossless(true);
        else encoder.set_lossy_quality(j.quality);
        encoder.set_string_parameter("chroma", identity(j) ? "444" : "420");
        if (j.codec == heif_compression_HEVC) {
            encoder.set_parameter("preset", "fast");
            encoder.set_string_parameter("x265:frame-threads", "1");
            encoder.set_string_parameter("x265:pools", "none");
        } else {
            encoder.set_integer_parameter("speed", 6);
            encoder.set_integer_parameter("threads", 1);
        }
        heif::ImageHandle first;
        if (j.pair) first = ctx.encode_image(make_image(first_image(j), nullptr), encoder);
        auto image = make_image(j.frame, j.input);
        heif::Context::EncodingOptions options;
        std::unique_ptr<heif_color_profile_nclx, decltype(&heif_nclx_color_profile_free)>
            n(profile(j, &options), heif_nclx_color_profile_free);
        if (j.frame.space == heif_colorspace_YCbCr) {
            heif::ColorProfile_nclx color;
            color.set_color_primaries(heif_color_primaries_ITU_R_BT_709_5);
            color.set_transfer_characteristics(heif_transfer_characteristic_IEC_61966_2_1);
            color.set_matrix_coefficients(heif_matrix_coefficients_ITU_R_BT_601_6);
            color.set_full_range_flag(true);
            image.set_nclx_color_profile(color);
        }
        auto handle = ctx.encode_image(image, encoder, options);
        assert(!handle.empty());
        if (j.pair) {
            assert(first.is_primary_image() && !handle.is_primary_image());
            ctx.set_primary_image(handle);
            assert(!first.is_primary_image() && handle.is_primary_image());
        }
    }
    Sink sink;
    try {
        ctx.write(sink);
        assert(false);
    } catch (const heif::Error& e) {
        assert(e.get_code() == sink_error().code && e.get_subcode() == sink_error().subcode);
        assert(e.get_message() == sink_error().message);
    }
    assert(sink.calls == 1);
    ctx.write_to_file(j.output);
    sink.path = j.output;
    ctx.write(sink);
    assert(sink.calls == 2);
}

static void decode(Job j) {
    heif::Context ctx;
    ctx.read_from_file(j.input);
    if (j.pair) {
        auto ids = ctx.get_list_of_top_level_image_IDs();
        assert(ids.size() == 2 && ctx.get_primary_image_ID() == ids[1]);
        auto first = ctx.get_image_handle(ids[0]);
        assert(first.get_width() == first_image(j).width && first.get_height() == first_image(j).height);
    }
    auto handle = ctx.get_primary_image_handle();
    Frame f = j.frame;
    assert(handle.get_width() == f.width && handle.get_height() == f.height);
    assert(handle.has_alpha_channel() == (f.components == 4));
    const auto image = handle.decode_image(f.space, f.chroma);
    FILE* file = fopen(j.output, "wb");
    assert(file);
    for (int p = 0; p < plane_count(f); ++p) {
        auto plane = layout(f, p);
        assert(image.get_bits_per_pixel_range(plane.channel) == f.depth);
        assert(image.get_width(plane.channel) == plane.width && image.get_height(plane.channel) == plane.height);
        size_t stride = 0;
        auto bytes = image.get_plane2(plane.channel, &stride);
        assert(bytes && stride >= plane.row);
        for (int y = 0; y < plane.height; ++y)
            assert(fwrite(bytes + y * stride, 1, plane.row, file) == plane.row);
    }
    assert(!fclose(file));
}

int main(int argc, char** argv) {
    auto job = parse_job(argc, argv);
    checked(heif_init(nullptr));
    try {
        if (job.encode) encode(job);
        else decode(job);
    } catch (const heif::Error& e) {
        fprintf(stderr, "%d/%d %s\n", e.get_code(), e.get_subcode(), e.get_message().c_str());
        return 2;
    }
    heif_deinit();
}
