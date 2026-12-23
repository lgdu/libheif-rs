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
#ifdef HEIF_CORE_METER
        // heif_context_write passes the file returned by swriter.get_data()
        // by value. Leave swriter's internal buffer and capacity in the peak.
        if (size) meter::mark_output(data, size);
#endif
        auto& output = *static_cast<Bytes*>(user);
        auto* bytes = static_cast<const uint8_t*>(data);
        if (size) output.insert(output.end(), bytes, bytes + size);
        return {heif_error_Ok, heif_suberror_Unspecified, nullptr};
    } catch (...) {
        return {heif_error_Encoding_error, heif_suberror_Unspecified, "memory writer failed"};
    }
}

void configure(heif_encoder* encoder, Codec codec, const Task& task, const char* chroma) {
    if (task.lossless()) {
        check(heif_encoder_set_lossless(encoder, true));
    } else {
        check(heif_encoder_set_lossy_quality(encoder, task.quality));
    }
    check(heif_encoder_set_parameter_string(encoder, "chroma", chroma));
    if (codec.format == heif_compression_HEVC) {
        check(heif_encoder_set_parameter_string(encoder, "preset", preset));
        check(heif_encoder_set_parameter_string(encoder, "x265:frame-threads", "1"));
        const auto pools = task.threads == 1 ? "none" : std::to_string(task.threads - 1);
        check(heif_encoder_set_parameter_string(encoder, "x265:pools", pools.c_str()));
    } else {
        check(heif_encoder_set_parameter_integer(encoder, "speed", av1_speed));
        check(heif_encoder_set_parameter_integer(encoder, "threads", task.threads));
        if (task.lossless()) check(heif_encoder_set_parameter_string(encoder, "tune", "ssim"));
    }
}

BenchResult encode(Codec codec, const Task& task, const Bytes& input) {
    const auto width = task.width, height = task.height;
    const bool fixture = task.heic_fixture();
    const auto fmt = task.native_format();
    const bool native = !fmt.empty();
    const bool mono = (fixture && task.mode.rfind("gray", 0) == 0) || fmt.substr(0, 4) == "gray";
    const bool is422 = (fixture && task.mode.rfind("422", 0) == 0) || fmt.substr(0, 6) == "yuv422";
    const bool is444 = (fixture && task.mode.rfind("444", 0) == 0) || fmt.substr(0, 6) == "yuv444";
    const int depth = (fixture || native) && task.mode.find("12") != std::string::npos ? 12 :
                      (fixture || native) && task.mode.find("10") != std::string::npos ? 10 : 8;
    const bool planar = task.mode == "i420" || fixture || native, extracting = task.mode == "capture";
    const bool identity = !planar && task.lossless();
    const size_t channels = task.rgba8() ? 4 : 3;
    if (width <= 0 || height <= 0) throw BenchError("invalid input dimensions");
    const auto cw = is444 ? width : width / 2 + width % 2;
    const auto ch = is422 || is444 ? height : height / 2 + height % 2;
    const size_t bytes = depth > 8 ? 2 : 1;
    const size_t pixels = static_cast<size_t>(width) * height;
    const size_t samples = pixels + (mono ? 0 : 2ull * cw * ch) + (task.planar_alpha() ? pixels : 0);
    if (input.size() != (planar ? bytes * samples : pixels * channels)) {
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
    // Both plugins preserve monochrome input with the 420 setting, as in heif-enc.
    if (!extracting) {
        // Keep libheif's separate alpha encoder defaults. In particular,
        // private x265 thread settings apply only to the colour encoder.
        configure(encoder, codec, task, is444 || identity ? "444" : is422 ? "422" : "420");
    }

    heif_image* image = nullptr;
    const auto space = mono ? heif_colorspace_monochrome : planar ? heif_colorspace_YCbCr : heif_colorspace_RGB;
    const auto layout = mono ? heif_chroma_monochrome : is422 ? heif_chroma_422 :
                        is444 ? heif_chroma_444 : planar ? heif_chroma_420 :
                        task.rgba8() ? heif_chroma_interleaved_RGBA : rgb;
    check(heif_image_create(width, height, space, layout, &image));
    auto img = own(image, heif_image_release);
    auto* src = input.data();
    auto copy = [&](heif_channel channel, int w, int h, size_t row) {
        check(heif_image_add_plane_safe(image, channel, w, h, depth,
                                        heif_context_get_security_limits(ctx.get())));
        size_t stride = 0;
        auto* dst = heif_image_get_plane2(image, channel, &stride);
        if (!dst || stride < row) throw BenchError("invalid input plane");
#ifdef HEIF_CORE_METER
        meter::Caller caller;
#endif
        for (int y = 0; y < h; ++y, src += row) {
            if (depth > 8) {
                // Raw files use little-endian words. Reference-only fixture
                // inputs and libheif use native order.
                for (size_t x = 0; x < row; x += 2) {
                    uint16_t sample;
                    if (fixture) std::memcpy(&sample, src + x, sizeof(sample));
                    else sample = src[x] | (uint16_t(src[x+1]) << 8);
                    if (sample >= (1u << depth)) throw BenchError("input sample exceeds declared bit depth");
                    std::memcpy(dst + y * stride + x, &sample, sizeof(sample));
                }
            } else {
                std::memcpy(dst + y * stride, src, row);
            }
        }
    };
    if (planar) {
        copy(heif_channel_Y, width, height, width * bytes);
        if (!mono) {
            copy(heif_channel_Cb, cw, ch, cw * bytes);
            copy(heif_channel_Cr, cw, ch, cw * bytes);
        }
        if (task.planar_alpha()) copy(heif_channel_Alpha, width, height, width * bytes);
        if (!fixture && !native) {
            auto profile = own(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
            check(heif_image_set_nclx_color_profile(image, profile.get()));
        }
    } else {
        copy(plane, width, height, static_cast<size_t>(width) * channels);
    }
    heif_error status;
    if (task.mode == "limited" || fixture || native || task.lossless()) {
        // RGB lossless uses identity matrix coding (G, B, R) at 4:4:4.
        // Native planes use matching input and output profiles.
        auto profile = own(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
        check(heif_nclx_color_profile_set_color_primaries(profile.get(), 1));
        const bool full = task.mode.find("limited") == std::string::npos;
        check(heif_nclx_color_profile_set_transfer_characteristics(profile.get(), full ? 13 : 1));
        const int matrix = identity ? 0 : full ? 6 : 1;
        check(heif_nclx_color_profile_set_matrix_coefficients(profile.get(), matrix));
        profile->full_range_flag = full;
        if (fixture || native) check(heif_image_set_nclx_color_profile(image, profile.get()));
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
    const bool native_planes = task.mode == "verify-native" || task.planar_output();
    const bool verify = task.mode == "verify420" || task.mode == "verify-native";
    const bool planar = task.mode == "i420" || native_planes || verify;
    const bool extracting = task.mode == "capture";
    const bool packed_wide = task.wide_rgb();
    const bool rgba8 = task.rgba8();
    const auto packed = task.mode == "rgb-le" ? heif_chroma_interleaved_RRGGBB_LE :
                        task.mode == "rgb-be" ? heif_chroma_interleaved_RRGGBB_BE :
                        task.mode == "rgba-le" ? heif_chroma_interleaved_RRGGBBAA_LE :
                        task.mode == "rgba-be" ? heif_chroma_interleaved_RRGGBBAA_BE :
                        rgba8 ? heif_chroma_interleaved_RGBA : rgb;
    if (extracting) capture::install_decoder();
    const auto start = Clock::now();
    auto ctx = own(heif_context_alloc(), heif_context_free);
    heif_context_set_max_decoding_threads(ctx.get(), 0);
    check(heif_context_read_from_memory_without_copy(ctx.get(), input.data(), input.size(), nullptr));
    heif_image_handle* primary = nullptr;
    check(heif_context_get_primary_image_handle(ctx.get(), &primary));
    auto handle = own(primary, heif_image_handle_release);
    const auto bits = heif_image_handle_get_luma_bits_per_pixel(primary);
    // Bitstream capture is depth-independent. The I420 diagnostics still
    // require 8-bit input and reject wider pictures before conversion.
    const bool wide = bits == 10 || bits == 12;
    const bool allow_wide = task.mode == "rgb" || native_planes || extracting || packed_wide;
    // Never accept opaque fallback as a measurement of the two-image path.
    if (bool(heif_image_handle_has_alpha_channel(primary)) != (rgba8 || task.planar_alpha()) ||
        (bits != 8 && !(allow_wide && wide))) {
        throw BenchError("unsupported primary image depth or alpha");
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
    // Preserve native samples and the source profile in both planar paths.
    if (verify || native_planes) options->output_image_nclx_profile_passthrough = 1;
    heif_image* image = nullptr;
    // Undefined requests the source layout without a forced 444 -> 420 conversion.
    const auto colorspace = native_planes ? heif_colorspace_undefined :
                            planar ? heif_colorspace_YCbCr : heif_colorspace_RGB;
    const auto chroma = native_planes ? heif_chroma_undefined : planar ? heif_chroma_420 : packed;
    const auto status = heif_decode_image(primary, &image, colorspace, chroma, options.get());
    if (extracting) return capture::finish(task, status, start);
    check(status);
    auto img = own(image, heif_image_release);
    if (planar) {
        const auto layout = heif_image_get_chroma_format(image);
        const bool mono = layout == heif_chroma_monochrome;
        int count = mono ? 1 : 3;
        heif_channel channels[4] = {heif_channel_Y, heif_channel_Cb, heif_channel_Cr};
        if (task.planar_alpha()) channels[count++] = heif_channel_Alpha;
        const uint8_t* data[4] = {};
        size_t strides[4] = {};
        for (int i = 0; i < count; ++i) {
            data[i] = heif_image_get_plane_readonly2(image, channels[i], &strides[i]);
        }
        // libheif returns strided views. Stop with those views live, without
        // charging it for a packed copy or any verification work.
        const auto elapsed = finish(start);
        if (heif_image_get_colorspace(image) != (mono ? heif_colorspace_monochrome : heif_colorspace_YCbCr) ||
            (layout != heif_chroma_420 && !(native_planes &&
             (mono || layout == heif_chroma_422 || layout == heif_chroma_444)))) {
            throw BenchError("unsupported native chroma layout");
        }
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
            if (native_planes) {
                const uint8_t code = mono ? 3 : layout == heif_chroma_422 ? 2 : layout == heif_chroma_444 ? 1 : 0;
                const uint8_t format[] = {uint8_t(bits), code};
                emit(task.fd, format, sizeof(format));
                length += sizeof(format);
            }
        }
        // The wide-plane wire format is low-aligned little-endian u16 even
        // when the library stores samples in a different host byte order.
        Bytes little_endian(task.fd >= 0 && wide ? size_t(task.width) * 2 : 0);
        for (int i = 0; i < count; ++i) {
            const auto channel = channels[i];
            const bool uv = channel == heif_channel_Cb || channel == heif_channel_Cr;
            const int w = uv && layout != heif_chroma_444 ? (task.width + 1) / 2 : task.width;
            const int h = uv && layout == heif_chroma_420 ? (task.height + 1) / 2 : task.height;
            const size_t row = size_t(w) * (wide ? 2 : 1);
            length += row * h;
            const auto stride = strides[i];
            const auto* pixels = data[i];
            if (!pixels || stride < row ||
                heif_image_get_width(image, channel) != w || heif_image_get_height(image, channel) != h ||
                heif_image_get_bits_per_pixel_range(image, channel) != bits ||
                heif_image_get_bits_per_pixel(image, channel) != (wide ? 16 : 8)) {
                throw BenchError("invalid planar layout");
            }
#ifdef HEIF_CORE_METER
            meter::mark_output(pixels, row, h, stride);
#endif
            if (task.fd >= 0) {
                for (int y = 0; y < h; ++y) {
                    const auto* source = pixels + y * stride;
                    if (wide) {
                        for (size_t x = 0; x < row; x += 2) {
                            uint16_t sample;
                            std::memcpy(&sample, source + x, sizeof(sample));
                            if (sample >= (1u << bits)) throw BenchError("sample exceeds declared bit depth");
                            little_endian[x] = uint8_t(sample);
                            little_endian[x+1] = uint8_t(sample >> 8);
                        }
                        source = little_endian.data();
                    }
                    emit(task.fd, source, row);
                }
            }
        }
        return {task.width, task.height, length, elapsed, probe::stats};
    }
    size_t stride = 0;
    auto* pixels = heif_image_get_plane_readonly2(image, plane, &stride);
    const auto elapsed = finish(start);

    const int width = heif_image_get_width(image, plane);
    const int height = heif_image_get_height(image, plane);
    const bool rgba = task.mode == "rgba-le" || task.mode == "rgba-be";
    const int bytes = packed_wide ? (rgba ? 8 : 6) : rgba8 ? 4 : 3;
    // libheif promotes 8-bit input to 10 significant bits for wide RGB.
    const int depth = packed_wide ? (bits == 8 ? 10 : bits) : 8;
    const size_t row = static_cast<size_t>(width) * bytes;
    if (!pixels || width <= 0 || height <= 0 || stride < row ||
        heif_image_get_chroma_format(image) != packed ||
        heif_image_get_bits_per_pixel(image, plane) != bytes * 8 ||
        heif_image_get_bits_per_pixel_range(image, plane) != depth) {
        throw BenchError("invalid decoded RGB layout");
    }
#ifdef HEIF_CORE_METER
    meter::mark_output(pixels, row, height, stride);
#endif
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
    } else if (task.mode != "rgb" && !task.rgba8() && task.mode != "capture" && task.mode != "verify420" &&
               task.mode != "verify-native" && !task.planar_output() && !task.wide_rgb() &&
               !task.heic_fixture() && task.native_format().empty() &&
               task.mode != "rgb-lossless" && task.mode != "limited") {
        throw BenchError("invalid reference mode");
    }
    const auto input = read_input();
#ifdef HEIF_CORE_METER
    if (task.mode != "rgb" && !task.planar_output() && !task.wide_rgb() && !task.rgba8() &&
        task.native_format().empty() && task.mode != "rgb-lossless") {
        throw BenchError("invalid core mode");
    }
    meter::start_output();
#endif
    const auto result = task.encoding() ? encode(codec, task, input) : decode(codec, task, input);
#ifdef HEIF_CORE_METER
    const auto stats = meter::stats();
    const auto output = meter::output_stats();
    if (stats.invalid || (!stats.allocations && !stats.calls) ||
        (stats.allocations && output.excluded_output_bytes != result.output_bytes)) {
        throw BenchError("invalid core measurement");
    }
    std::cout << stats.native_ns << ' ' << stats.caller_ns << ' '
              << stats.peak_bytes << ' ' << stats.allocations << ' ' << stats.calls << ' '
              << output.working_peak_bytes << ' ' << output.excluded_output_bytes << ' ';
#endif
    return result;
}
} // namespace

int main(int argc, char** argv) {
    return launch(argc, argv, run, info);
}
