// SPDX-License-Identifier: LGPL-3.0-or-later
// One original-libheif operation on a regular file passed as stdin by run.py.
#include <dav1d/dav1d.h>
#include <libheif/heif.h>

#include <libheif/heif_items.h>
#include "capture.h"
#include "probe.h"
#ifdef HEIF_CORE_METER
#include "meter.h"
#endif

namespace {
Clock::duration finish(Clock::time_point start) {
    const auto elapsed = Clock::now() - start;
#ifdef HEIF_CORE_METER
    meter::stop();
#endif
    return elapsed;
}

constexpr auto rgb = heif_chroma_interleaved_RGB;
constexpr auto plane = heif_channel_interleaved;
struct Codec {
    heif_compression_format format;
    const char* encoder;
    const char* decoder;
};

constexpr Codec heic{heif_compression_HEVC, "x265", "libde265"};
constexpr Codec avif{heif_compression_AV1, "aom", "dav1d"};

void check(heif_error error) {
    if (error.code != heif_error_Ok) {
        // The library's free-form message may contain data from the source.
        throw BenchError("libheif error " + std::to_string(error.code) + "/" +
                    std::to_string(error.subcode));
    }
}

struct Library {
    Library() {
        if (std::strcmp(heif_get_version(), "1.23.7") != 0 ||
            heif_get_version_number() != LIBHEIF_NUMERIC_VERSION) {
            throw BenchError("expected libheif 1.23.7 headers and runtime");
        }
        check(heif_init(nullptr));
    }
    ~Library() { heif_deinit(); }
};

const heif_encoder_descriptor* encoder_for(Codec codec) {
    const heif_encoder_descriptor* descriptor = nullptr;
    if (heif_get_encoder_descriptors(codec.format, codec.encoder, &descriptor, 1) != 1) {
        throw BenchError(std::string("missing encoder ") + codec.encoder);
    }
    return descriptor;
}

void info() {
    Library init;
    std::cout << "libheif\t" << heif_get_version() << "\ncompiler\t" << __VERSION__
              << "\ndav1d_runtime\t" << dav1d_version()
              << "\nx265_preset\t" << preset << "\naom_speed\t" << av1_speed << '\n';
    for (auto codec : {heic, avif}) {
        auto* enc = encoder_for(codec);
        const heif_decoder_descriptor* dec = nullptr;
        if (heif_get_decoder_descriptors(codec.format, &dec, 1) != 1 ||
            std::strcmp(heif_decoder_descriptor_get_id_name(dec), codec.decoder) != 0) {
            throw BenchError(std::string("expected decoder ") + codec.decoder);
        }
        std::cout << codec.encoder << '\t' << heif_encoder_descriptor_get_name(enc) << '\n'
                  << codec.decoder << '\t' << heif_decoder_descriptor_get_name(dec) << '\n';
    }
}

heif_error append(heif_context*, const void* data, size_t size, void* user) noexcept {
#ifdef HEIF_CORE_METER
    meter::Caller caller;
#endif
    try {
        auto& output = *static_cast<Bytes*>(user);
        auto* bytes = static_cast<const uint8_t*>(data);
        if (size) output.insert(output.end(), bytes, bytes + size);
        return {heif_error_Ok, heif_suberror_Unspecified, nullptr};
    } catch (...) {
        return {heif_error_Encoding_error, heif_suberror_Unspecified, "memory writer failed"};
    }
}

void configure(heif_encoder* encoder, Codec codec, int quality, int threads) {
    check(heif_encoder_set_lossy_quality(encoder, quality));
    check(heif_encoder_set_parameter_string(encoder, "chroma", "420"));
    if (codec.format == heif_compression_HEVC) {
        check(heif_encoder_set_parameter_string(encoder, "preset", preset));
        check(heif_encoder_set_parameter_string(encoder, "x265:frame-threads", "1"));
        const auto pools = threads == 1 ? "none" : std::to_string(threads - 1);
        check(heif_encoder_set_parameter_string(encoder, "x265:pools", pools.c_str()));
    } else {
        check(heif_encoder_set_parameter_integer(encoder, "speed", av1_speed));
        check(heif_encoder_set_parameter_integer(encoder, "threads", threads));
    }
}

BenchResult encode(Codec codec, const Task& task, const Bytes& input) {
    const auto width = task.width, height = task.height;
    const bool planar = task.mode == "i420", extracting = task.mode == "capture";
    if (width <= 0 || height <= 0 || input.size() !=
        (planar ? task.i420_size() : static_cast<size_t>(width) * height * 3)) {
        throw BenchError("incorrect pixel buffer size");
    }
    if (extracting) {
        capture::install_encoder(codec.format);
        codec.encoder = capture::id;
    }
    const auto start = Clock::now();
    auto ctx = own(heif_context_alloc(), heif_context_free);
    heif_encoder* encoder = nullptr;
    check(heif_context_get_encoder(ctx.get(), encoder_for(codec), &encoder));
    auto enc = own(encoder, heif_encoder_release);
    if (!extracting) configure(encoder, codec, task.quality, task.threads);

    heif_image* image = nullptr;
    check(heif_image_create(width, height, planar ? heif_colorspace_YCbCr : heif_colorspace_RGB,
                            planar ? heif_chroma_420 : rgb, &image));
    auto img = own(image, heif_image_release);
    auto* src = input.data();
    auto copy = [&](heif_channel channel, int w, int h, size_t row) {
        check(heif_image_add_plane_safe(image, channel, w, h, 8,
                                        heif_context_get_security_limits(ctx.get())));
        size_t stride = 0;
        auto* dst = heif_image_get_plane2(image, channel, &stride);
        if (!dst || stride < row) throw BenchError("invalid input plane");
#ifdef HEIF_CORE_METER
        meter::Caller caller;
#endif
        for (int y = 0; y < h; ++y, src += row) std::memcpy(dst + y * stride, src, row);
    };
    if (planar) {
        copy(heif_channel_Y, width, height, width);
        copy(heif_channel_Cb, width / 2, height / 2, width / 2);
        copy(heif_channel_Cr, width / 2, height / 2, width / 2);
        auto profile = own(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
        check(heif_image_set_nclx_color_profile(image, profile.get()));
    } else {
        copy(plane, width, height, static_cast<size_t>(width) * 3);
    }
    heif_error status;
    if (task.mode == "limited") {
        // Fixture generation only, outside the measured decode processes.
        auto profile = own(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
        check(heif_nclx_color_profile_set_color_primaries(profile.get(), 1));
        check(heif_nclx_color_profile_set_transfer_characteristics(profile.get(), 1));
        check(heif_nclx_color_profile_set_matrix_coefficients(profile.get(), 1));
        profile->full_range_flag = 0;
        auto options = own(heif_encoding_options_alloc(), heif_encoding_options_free);
        options->output_nclx_profile = profile.get();
        options->macOS_compatibility_workaround_no_nclx_profile = 0;
        status = heif_context_encode_image(ctx.get(), image, encoder, options.get(), nullptr);
    } else {
        status = heif_context_encode_image(ctx.get(), image, encoder, nullptr, nullptr);
    }
    if (extracting) return capture::finish(task, status, start);
    check(status);
    Bytes output;
    heif_writer writer{1, append};
    check(heif_context_write(ctx.get(), &writer, &output));
    const auto elapsed = finish(start);

    if (output.empty()) throw BenchError("empty encoded output");
    if (task.fd >= 0) emit(task.fd, output.data(), output.size());
    return {width, height, output.size(), elapsed, probe::stats};
}

BenchResult decode(Codec codec, const Task& task, const Bytes& input) {
    const bool verify = task.mode == "verify420";
    const bool planar = task.mode == "i420" || verify, extracting = task.mode == "capture";
    if (extracting) capture::install_decoder();
    const auto start = Clock::now();
    auto ctx = own(heif_context_alloc(), heif_context_free);
    heif_context_set_max_decoding_threads(ctx.get(), 0);
    check(heif_context_read_from_memory_without_copy(ctx.get(), input.data(), input.size(), nullptr));
    heif_image_handle* primary = nullptr;
    check(heif_context_get_primary_image_handle(ctx.get(), &primary));
    auto handle = own(primary, heif_image_handle_release);
    if (heif_image_handle_has_alpha_channel(primary) ||
        heif_image_handle_get_luma_bits_per_pixel(primary) != 8) {
        throw BenchError("this baseline requires an opaque 8-bit primary image");
    }

    auto options = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    if (extracting && heif_item_get_item_type(ctx.get(), heif_image_handle_get_item_id(primary)) !=
        (task.hevc() ? heif_item_type_hvc1 : heif_item_type_av01)) {
        throw BenchError("diagnostics require a single coded primary image");
    }
    options->decoder_id = extracting ? capture::id : codec.decoder;
    options->num_codec_threads = task.threads;
    options->strict_decoding = 1;
    options->ignore_transformations = 0;
    // Verify source planes before any implicit conversion to the default
    // sRGB profile. Keep the timed RGB8 request exactly as before.
    if (verify) options->output_image_nclx_profile_passthrough = 1;
    heif_image* image = nullptr;
    const auto status = heif_decode_image(primary, &image,
        planar ? heif_colorspace_YCbCr : heif_colorspace_RGB,
        planar ? heif_chroma_420 : rgb, options.get());
    if (extracting) return capture::finish(task, status, start);
    check(status);
    auto img = own(image, heif_image_release);
    if (planar) {
        const auto elapsed = Clock::now() - start;
        if (heif_image_get_chroma_format(image) != heif_chroma_420) throw BenchError("expected I420");
        size_t length = 0;
        if (verify) {
            heif_color_profile_nclx* nclx = nullptr;
            check(heif_image_get_nclx_color_profile(image, &nclx));
            auto color = own(nclx, heif_nclx_color_profile_free);
            for (int field : {int(color->color_primaries), int(color->transfer_characteristics),
                              int(color->matrix_coefficients)}) {
                const uint8_t bytes[] = {uint8_t(field >> 8), uint8_t(field)};
                emit(task.fd, bytes, sizeof(bytes));
            }
            const uint8_t full = color->full_range_flag != 0;
            emit(task.fd, &full, 1);
            length = 7;
        }
        for (auto channel : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
            const int scale = channel == heif_channel_Y ? 1 : 2;
            const int w = (task.width + scale - 1) / scale, h = (task.height + scale - 1) / scale;
            length += static_cast<size_t>(w) * h;
            size_t stride = 0;
            auto* pixels = heif_image_get_plane_readonly2(image, channel, &stride);
            if (!pixels || stride < static_cast<size_t>(w) ||
                heif_image_get_width(image, channel) != w || heif_image_get_height(image, channel) != h ||
                heif_image_get_bits_per_pixel_range(image, channel) != 8) throw BenchError("invalid I420 layout");
            if (task.fd >= 0) {
                for (int y = 0; y < h; ++y) emit(task.fd, pixels + y * stride, w);
            }
        }
        return {task.width, task.height, length, elapsed, probe::stats};
    }
    size_t stride = 0;
    auto* pixels = heif_image_get_plane_readonly2(image, plane, &stride);
    const auto elapsed = finish(start);

    const int width = heif_image_get_width(image, plane);
    const int height = heif_image_get_height(image, plane);
    const size_t row = static_cast<size_t>(width) * 3;
    if (!pixels || width <= 0 || height <= 0 || stride < row ||
        heif_image_get_chroma_format(image) != rgb ||
        heif_image_get_bits_per_pixel_range(image, plane) != 8) {
        throw BenchError("invalid decoded RGB8 layout");
    }
    if (task.fd >= 0) {
        for (int y = 0; y < height; ++y) emit(task.fd, pixels + y * stride, row);
    }
    return {width, height, row * height, elapsed, probe::stats};
}

BenchResult run(const Task& task) {
    Library init;
    auto codec = task.hevc() ? heic : avif;
    if (task.mode == "observed" || task.mode == "i420") {
        if (task.encoding()) {
            probe::encoder(encoder_for(codec));
            codec.encoder = probe::id;
        } else {
            probe::decoder(codec.format, codec.decoder);
            codec.decoder = probe::id;
        }
    } else if (task.mode != "rgb" && task.mode != "capture" && task.mode != "verify420" &&
               task.mode != "limited") {
        throw BenchError("invalid reference mode");
    }
    const auto input = read_input();
#ifdef HEIF_CORE_METER
    if (task.mode != "rgb") throw BenchError("core metrics require RGB mode");
    meter::start();
#endif
    const auto result = task.encoding() ? encode(codec, task, input) : decode(codec, task, input);
#ifdef HEIF_CORE_METER
    const auto stats = meter::stats();
    if (stats.invalid) throw BenchError("invalid core measurement");
    std::cout << stats.native_ns << ' ' << stats.caller_ns << ' '
              << stats.peak_bytes << ' ' << stats.allocations << ' ' << stats.calls << ' ';
#endif
    return result;
}
} // namespace

int main(int argc, char** argv) {
    return launch(argc, argv, run, info);
}
