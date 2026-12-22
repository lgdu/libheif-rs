// SPDX-License-Identifier: LGPL-3.0-or-later
// One original-libheif operation on a regular file passed as stdin by run.py.
#include <dav1d/dav1d.h>
#include <libheif/heif.h>

#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <vector>

namespace {
using Bytes = std::vector<uint8_t>;
using Clock = std::chrono::steady_clock;
struct Error : std::runtime_error {
    using std::runtime_error::runtime_error;
};
constexpr auto rgb = heif_chroma_interleaved_RGB;
constexpr auto plane = heif_channel_interleaved;
constexpr auto preset = "medium";
constexpr int av1_speed = 6;

struct Codec {
    heif_compression_format format;
    const char* encoder;
    const char* decoder;
};

constexpr Codec heic{heif_compression_HEVC, "x265", "libde265"};
constexpr Codec avif{heif_compression_AV1, "aom", "dav1d"};

template<class T, class Release>
auto own(T* ptr, Release release) {
    if (!ptr) throw Error("libheif allocation failed");
    return std::unique_ptr<T, Release>(ptr, release);
}

void check(heif_error error) {
    if (error.code != heif_error_Ok) {
        // The library's free-form message may contain data from the source.
        throw Error("libheif error " + std::to_string(error.code) + "/" +
                    std::to_string(error.subcode));
    }
}

struct Library {
    Library() {
        if (std::strcmp(heif_get_version(), "1.23.7") != 0 ||
            heif_get_version_number() != LIBHEIF_NUMERIC_VERSION) {
            throw Error("expected libheif 1.23.7 headers and runtime");
        }
        check(heif_init(nullptr));
    }
    ~Library() { heif_deinit(); }
};

const heif_encoder_descriptor* encoder_for(Codec codec) {
    const heif_encoder_descriptor* descriptor = nullptr;
    if (heif_get_encoder_descriptors(codec.format, codec.encoder, &descriptor, 1) != 1) {
        throw Error(std::string("missing encoder ") + codec.encoder);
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
            throw Error(std::string("expected decoder ") + codec.decoder);
        }
        std::cout << codec.encoder << '\t' << heif_encoder_descriptor_get_name(enc) << '\n'
                  << codec.decoder << '\t' << heif_decoder_descriptor_get_name(dec) << '\n';
    }
}

Bytes read_input() {
    struct stat st{};
    if (fstat(STDIN_FILENO, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size <= 0) {
        throw Error("expected nonempty regular input");
    }
    Bytes data(static_cast<size_t>(st.st_size));
    if (std::fread(data.data(), 1, data.size(), stdin) != data.size()) {
        throw Error("failed to read full input");
    }
    return data;
}

// Only the untimed preparation pass exports pixels or an encoded fixture.
void emit(int fd, const uint8_t* data, size_t size) {
    while (size) {
        auto n = write(fd, data, size);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) throw Error("failed to write temporary fixture");
        data += n;
        size -= static_cast<size_t>(n);
    }
}

heif_error append(heif_context*, const void* data, size_t size, void* user) noexcept {
    try {
        auto& output = *static_cast<Bytes*>(user);
        auto* bytes = static_cast<const uint8_t*>(data);
        if (size) output.insert(output.end(), bytes, bytes + size);
        return {heif_error_Ok, heif_suberror_Unspecified, nullptr};
    } catch (...) {
        return {heif_error_Encoding_error, heif_suberror_Unspecified, "memory writer failed"};
    }
}

struct Result {
    int width;
    int height;
    size_t output_bytes;
    Clock::duration time;
};

Result encode(Codec codec, int threads, int quality, int width, int height,
              const Bytes& input, int output_fd) {
    if (width <= 0 || height <= 0 ||
        static_cast<uint64_t>(width) * height * 3 != input.size()) {
        throw Error("incorrect RGB8 buffer size");
    }

    const auto start = Clock::now();
    auto ctx = own(heif_context_alloc(), heif_context_free);
    heif_encoder* encoder = nullptr;
    check(heif_context_get_encoder(ctx.get(), encoder_for(codec), &encoder));
    auto enc = own(encoder, heif_encoder_release);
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

    heif_image* image = nullptr;
    check(heif_image_create(width, height, heif_colorspace_RGB, rgb, &image));
    auto img = own(image, heif_image_release);
    check(heif_image_add_plane_safe(image, plane, width, height, 8,
                                    heif_context_get_security_limits(ctx.get())));
    size_t stride = 0;
    auto* dst = heif_image_get_plane2(image, plane, &stride);
    const size_t row = static_cast<size_t>(width) * 3;
    if (!dst || stride < row) throw Error("invalid input plane");
    for (int y = 0; y < height; ++y) {
        std::memcpy(dst + y * stride, input.data() + y * row, row);
    }
    check(heif_context_encode_image(ctx.get(), image, encoder, nullptr, nullptr));
    Bytes output;
    heif_writer writer{1, append};
    check(heif_context_write(ctx.get(), &writer, &output));
    const auto elapsed = Clock::now() - start;

    if (output.empty()) throw Error("empty encoded output");
    if (output_fd >= 0) emit(output_fd, output.data(), output.size());
    return {width, height, output.size(), elapsed};
}

Result decode(Codec codec, int threads, const Bytes& input, int output_fd) {
    const auto start = Clock::now();
    auto ctx = own(heif_context_alloc(), heif_context_free);
    heif_context_set_max_decoding_threads(ctx.get(), 0);
    check(heif_context_read_from_memory_without_copy(ctx.get(), input.data(), input.size(), nullptr));
    heif_image_handle* primary = nullptr;
    check(heif_context_get_primary_image_handle(ctx.get(), &primary));
    auto handle = own(primary, heif_image_handle_release);
    if (heif_image_handle_has_alpha_channel(primary) ||
        heif_image_handle_get_luma_bits_per_pixel(primary) != 8) {
        throw Error("this baseline requires an opaque 8-bit primary image");
    }

    auto options = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    options->decoder_id = codec.decoder;
    options->num_codec_threads = threads;
    options->strict_decoding = 1;
    options->ignore_transformations = 0;
    heif_image* image = nullptr;
    check(heif_decode_image(primary, &image, heif_colorspace_RGB, rgb, options.get()));
    auto img = own(image, heif_image_release);
    size_t stride = 0;
    auto* pixels = heif_image_get_plane_readonly2(image, plane, &stride);
    const auto elapsed = Clock::now() - start;

    const int width = heif_image_get_width(image, plane);
    const int height = heif_image_get_height(image, plane);
    const size_t row = static_cast<size_t>(width) * 3;
    if (!pixels || width <= 0 || height <= 0 || stride < row ||
        heif_image_get_chroma_format(image) != rgb ||
        heif_image_get_bits_per_pixel_range(image, plane) != 8) {
        throw Error("invalid decoded RGB8 layout");
    }
    if (output_fd >= 0) {
        for (int y = 0; y < height; ++y) emit(output_fd, pixels + y * stride, row);
    }
    return {width, height, row * height, elapsed};
}

void run(char** argv) {
    const std::string name = argv[1];
    const int threads = std::stoi(argv[2]), quality = std::stoi(argv[3]);
    const int width = std::stoi(argv[4]), height = std::stoi(argv[5]);
    const int fd = std::stoi(argv[6]);
    if (threads < 1 || threads > 64 || quality < 0 || quality > 100 ||
        (name != "heic-encode" && name != "heic-decode" &&
         name != "avif-encode" && name != "avif-decode")) {
        throw Error("invalid worker arguments");
    }
    const auto codec = name.substr(0, 4) == "heic" ? heic : avif;
    Library init;
    const auto input = read_input();
    auto result = name.substr(5) == "encode"
        ? encode(codec, threads, quality, width, height, input, fd)
        : decode(codec, threads, input, fd);
    const auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(result.time).count();
    std::cout << result.width << ' ' << result.height << ' ' << result.output_bytes
              << ' ' << ns << std::endl;
}
} // namespace

int main(int argc, char** argv) try {
    if (argc == 2 && std::string(argv[1]) == "info") {
        info();
        return 0;
    }
    if (argc != 7) throw Error("use run.py to invoke the worker");
    // Fork from a small, single-threaded native launcher before loading any
    // input. The Python controller's RSS and preparation jobs never count.
    const auto pid = fork();
    if (pid < 0) throw Error("fork failed");
    if (pid == 0) {
        run(argv);
        return 0;
    }
    rusage usage{};
    int status = 0;
    while (wait4(pid, &status, 0, &usage) < 0) {
        if (errno != EINTR) throw Error("wait4 failed");
    }
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        if (WIFSIGNALED(status)) throw Error("worker signal " + std::to_string(WTERMSIG(status)));
        return 1;
    }
    std::cout << usage.ru_maxrss << '\n';
    return 0;
} catch (const Error& ex) {
    // Only our own fixed messages and error codes belong on the control channel.
    std::cout << "error\t" << ex.what() << '\n';
    return 1;
} catch (const std::exception&) {
    std::cout << "error\tworker exception\n";
    return 1;
}
