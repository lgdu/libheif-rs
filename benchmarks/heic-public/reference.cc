// SPDX-License-Identifier: LGPL-3.0-or-later
// Decode the same primary using only the libheif 1.23.7 public API.
#include <libheif/heif.h>
#include <libheif/heif_items.h>

#include <csignal>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>

struct Rejected : std::runtime_error {
    using std::runtime_error::runtime_error;
};

static void check(heif_error e) {
    if (e.code == heif_error_Ok) return;
    if (e.code == heif_error_Input_does_not_exist || e.code == heif_error_Plugin_loading_error ||
        (e.code == heif_error_Memory_allocation_error && e.subcode != heif_suberror_Security_limit_exceeded))
        throw std::runtime_error(e.message);
    throw Rejected(e.message);
}

template<class T, class Free> static auto own(T* p, Free release) {
    if (!p) throw std::runtime_error("missing libheif object");
    return std::unique_ptr<T, Free>(p, release);
}

static void require_decoder(heif_compression_format format, const char* name) {
    const heif_decoder_descriptor* codecs[16];
    int n = heif_get_decoder_descriptors(format, codecs, 16);
    for (int i = 0; i < n; ++i) {
        const char* id = heif_decoder_descriptor_get_id_name(codecs[i]);
        if (id && !std::strcmp(id, name)) return;
    }
    throw std::runtime_error(std::string(name) + " unavailable");
}

static void run(const char* file, int threads, std::string_view mode) {
    heif_chroma chroma;
    if (mode == "info") chroma = heif_chroma_undefined;
    else if (mode == "rgb8") chroma = heif_chroma_interleaved_RGB;
    else if (mode == "rgba8") chroma = heif_chroma_interleaved_RGBA;
    else if (mode == "wide") chroma = heif_chroma_interleaved_RRGGBB_LE;
    else if (mode == "wide-alpha") chroma = heif_chroma_interleaved_RRGGBBAA_LE;
    else throw std::runtime_error("unknown output mode");

    if (!std::filesystem::is_regular_file(file)) throw std::runtime_error("expected a regular file");
    auto ctx = own(heif_context_alloc(), heif_context_free);
    heif_context_set_max_decoding_threads(ctx.get(), threads == 1 ? 0 : threads);
    check(heif_context_read_from_file(ctx.get(), file, nullptr));
    heif_image_handle* handle = nullptr;
    check(heif_context_get_primary_image_handle(ctx.get(), &handle));
    auto primary = own(handle, heif_image_handle_release);
    const auto id = heif_image_handle_get_item_id(handle);
    const auto type = heif_item_get_item_type(ctx.get(), id);
    const bool grid = type == heif_item_type_grid;
    // The AV1 negative control is an independent av01 item. Never infer
    // the decoder from the filename or primary brand.
    const bool av1 = type == heif_item_type_av01;
    const char* decoder = av1 ? "dav1d" : "libde265";
    require_decoder(av1 ? heif_compression_AV1 : heif_compression_HEVC, decoder);
    const int w = heif_image_handle_get_width(handle), h = heif_image_handle_get_height(handle);
    if (mode == "info") {
        std::cout << w << ' ' << h << ' ' << heif_image_handle_get_luma_bits_per_pixel(handle)
                  << ' ' << heif_image_handle_has_alpha_channel(handle) << ' '
                  << heif_context_get_number_of_top_level_images(ctx.get()) << ' ' << grid << '\n';
        return;
    }

    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->decoder_id = decoder;
    opts->strict_decoding = 1;
    opts->num_codec_threads = grid ? 1 : threads;
    heif_image* img = nullptr;
    check(heif_decode_image(handle, &img, heif_colorspace_RGB, chroma, opts.get()));
    auto decoded = own(img, heif_image_release);
    const auto channel = heif_channel_interleaved;
    size_t stride = 0;
    const auto* plane = heif_image_get_plane_readonly2(img, channel, &stride);
    const bool wide = mode == "wide" || mode == "wide-alpha";
    const int channels = (mode == "rgba8" || mode == "wide-alpha") ? 4 : 3;
    const size_t row = size_t(w) * channels * (wide ? 2 : 1);
    if (!plane || w <= 0 || h <= 0 || stride < row || heif_image_get_chroma_format(img) != chroma ||
        heif_image_get_width(img, channel) != w || heif_image_get_height(img, channel) != h)
        throw std::runtime_error("unexpected decoded plane layout");
    std::cout << w << ' ' << h << ' ' << heif_image_get_bits_per_pixel_range(img, channel) << '\n';
    for (int y = 0; y < h; ++y)
        std::cout.write(reinterpret_cast<const char*>(plane + y * stride), row);
}

int main(int argc, char** argv) try {
    if (argc != 4 || (std::strcmp(argv[2], "1") && std::strcmp(argv[2], "4")))
        throw std::runtime_error("expected file, threads (1 or 4), mode");
    if (std::strcmp(heif_get_version(), "1.23.7") || heif_get_version_number() != LIBHEIF_NUMERIC_VERSION)
        throw std::runtime_error("expected libheif 1.23.7");
    if (heif_init(nullptr).code != heif_error_Ok)
        throw std::runtime_error("cannot initialize libheif");
    struct Cleanup { ~Cleanup() { heif_deinit(); } } cleanup;
#ifdef SIGPIPE
    std::signal(SIGPIPE, SIG_IGN);
#endif
    run(argv[1], argv[2][0] - '0', argv[3]);
    if (!std::cout.flush()) throw std::runtime_error("cannot write output");
    return 0;
} catch (const Rejected& e) {
    std::cerr << e.what() << '\n';
    return 1;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 2;
}
