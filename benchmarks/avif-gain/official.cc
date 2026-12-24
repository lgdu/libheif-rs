// SPDX-License-Identifier: LGPL-3.0-or-later
// Read a single AVIF primary through the libheif public API, including alpha.
#include <libheif/heif.h>
#include <charconv>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

namespace {
using Error = std::runtime_error;

void check(heif_error result) {
    if (result.code != heif_error_Ok)
        throw Error(result.message ? result.message : "libheif error");
}

template<class T, class F>
auto own(T* ptr, F release) {
    if (!ptr) throw Error("missing libheif object");
    return std::unique_ptr<T, F>(ptr, release);
}

struct Library {
    Library() {
        if (std::strcmp(heif_get_version(), "1.23.7") ||
            heif_get_version_number() != LIBHEIF_NUMERIC_VERSION)
            throw Error("expected libheif 1.23.7");
        check(heif_init(nullptr));
    }
    ~Library() { heif_deinit(); }
};

void require_dav1d() {
    // libheif may otherwise fall back when a requested plugin is absent.
    const heif_decoder_descriptor* codecs[16];
    int count = heif_get_decoder_descriptors(heif_compression_AV1, codecs, 16);
    for (int i = 0; i < count; ++i) {
        const char* id = heif_decoder_descriptor_get_id_name(codecs[i]);
        if (id && !std::strcmp(id, "dav1d")) return;
    }
    throw Error("missing dav1d decoder");
}

// A separately selected AV1 item may contain layers absent from the
// primary. Compare its native planes without changing the primary replay.
void write_yuv420(const heif_image* image, int depth) {
    const int w = heif_image_get_width(image, heif_channel_Y);
    const int h = heif_image_get_height(image, heif_channel_Y);
    if (w <= 0 || h <= 0 || uint64_t(w)*h > 142606336 ||
        heif_image_get_chroma_format(image) != heif_chroma_420)
        throw Error("unexpected planar layout");
    if (std::printf("%d %d %d 1\n", w, h, depth) < 0) throw Error("output failed");
    for (auto channel : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
        const int cols = channel == heif_channel_Y ? w : (w + 1) / 2;
        const int rows = channel == heif_channel_Y ? h : (h + 1) / 2;
        const size_t length = size_t(cols) * (depth == 8 ? 1 : 2);
        size_t stride = 0;
        const auto* bytes = heif_image_get_plane_readonly2(image, channel, &stride);
        if (!bytes || stride < length || heif_image_get_width(image, channel) != cols ||
            heif_image_get_height(image, channel) != rows ||
            heif_image_get_bits_per_pixel_range(image, channel) != depth)
            throw Error("unexpected plane");
        for (int y = 0; y < rows; ++y)
            if (std::fwrite(bytes + y*stride, 1, length, stdout) != length)
                throw Error("output failed");
    }
    if (std::fflush(stdout)) throw Error("output failed");
}

void decode(const std::vector<uint8_t>& data, bool wide_rgba, heif_item_id id) {
    auto context = own(heif_context_alloc(), heif_context_free);
    heif_context_set_max_decoding_threads(context.get(), 0);
    check(heif_context_read_from_memory_without_copy(context.get(), data.data(), data.size(), nullptr));
    heif_image_handle* primary = nullptr;
    if (id) check(heif_context_get_image_handle(context.get(), id, &primary));
    else check(heif_context_get_primary_image_handle(context.get(), &primary));
    auto handle = own(primary, heif_image_handle_release);
    const int source_depth = heif_image_handle_get_luma_bits_per_pixel(primary);
    if (source_depth != 8 && source_depth != 10 && source_depth != 12)
        throw Error("unsupported bit depth");
    const bool alpha = heif_image_handle_has_alpha_channel(primary);
    if (wide_rgba && (source_depth != 8 || !alpha)) throw Error("expected 8-bit RGBA input");
    const int depth = wide_rgba ? 10 : source_depth;
    const int channels = alpha ? 4 : 3;
    const auto chroma = depth == 8
        ? (alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB)
        : (alpha ? heif_chroma_interleaved_RRGGBBAA_LE : heif_chroma_interleaved_RRGGBB_LE);
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->decoder_id = "dav1d";
    opts->num_codec_threads = 1;
    opts->strict_decoding = 1;
    opts->ignore_transformations = 0;
    opts->convert_hdr_to_8bit = 0;
    heif_image* decoded = nullptr;
    if (id) {
        if (alpha) throw Error("expected opaque AV1 item");
        // Preserve source NCLX. A null output profile otherwise requests default color conversion.
        opts->output_image_nclx_profile_passthrough = 1;
        check(heif_decode_image(primary, &decoded, heif_colorspace_undefined, heif_chroma_undefined, opts.get()));
        auto planes = own(decoded, heif_image_release);
        return write_yuv420(planes.get(), depth);
    }
    check(heif_decode_image(primary, &decoded, heif_colorspace_RGB, chroma, opts.get()));
    auto image = own(decoded, heif_image_release);

    constexpr auto plane = heif_channel_interleaved;
    const int w = heif_image_get_width(decoded, plane);
    const int h = heif_image_get_height(decoded, plane);
    const int bytes = channels * (depth == 8 ? 1 : 2);
    size_t stride = 0;
    const auto* pixels = heif_image_get_plane_readonly2(decoded, plane, &stride);
    if (!pixels || w <= 0 || h <= 0 || uint64_t(w) * h > 142606336 ||
        heif_image_get_chroma_format(decoded) != chroma || stride < size_t(w) * bytes ||
        heif_image_get_bits_per_pixel(decoded, plane) != 8 * bytes ||
        heif_image_get_bits_per_pixel_range(decoded, plane) != depth)
        throw Error("unexpected decoded layout");

    if (std::printf("%d %d %d %d\n", w, h, depth, channels) < 0) throw Error("output failed");
    const size_t row = size_t(w) * bytes;
    for (int y = 0; y < h; ++y) {
        if (std::fwrite(pixels + y * stride, 1, row, stdout) != row) throw Error("output failed");
    }
    if (std::fflush(stdout)) throw Error("output failed");
}
} // namespace

int main(int argc, char** argv) try {
    const bool wide_rgba = argc == 2 && !std::strcmp(argv[1], "--wide-rgba");
    heif_item_id id = 0;
    if (argc == 3 && !std::strcmp(argv[1], "--item-yuv")) {
        const char* end = argv[2] + std::strlen(argv[2]);
        auto parsed = std::from_chars(argv[2], end, id);
        if (parsed.ec != std::errc{} || parsed.ptr != end || !id) throw Error("bad item ID");
    } else if (argc != 1 && !wide_rgba) throw Error("expected --wide-rgba, --item-yuv ID or no argument");
    struct stat st{};
    if (fstat(STDIN_FILENO, &st) || !S_ISREG(st.st_mode) ||
        st.st_size <= 0 || st.st_size > 256 * 1024 * 1024)
        throw Error("expected nonempty regular input up to 256 MiB");
    std::vector<uint8_t> data(static_cast<size_t>(st.st_size));
    if (std::fread(data.data(), 1, data.size(), stdin) != data.size())
        throw Error("incomplete input");
    Library library;
    require_dav1d();
    decode(data, wide_rgba, id);
    return 0;
} catch (const std::exception& error) {
    std::fprintf(stderr, "%.180s\n", error.what());
    return 1;
}
