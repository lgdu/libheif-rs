// SPDX-License-Identifier: LGPL-3.0-or-later
// Independent libheif 1.23.7 baseline. The library supplies the two
// encoders, grid, item graph and container writer. Its generic item APIs
// take the version-zero tmap payload and alternate colour properties below.
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <libheif/heif_properties.h>
#include <libheif/heif_tiling.h>
#include <charconv>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

namespace {
using Bytes = std::vector<uint8_t>;
using Error = std::runtime_error;
using Clock = std::chrono::steady_clock;

void check(heif_error e) {
    if (e.code != heif_error_Ok)
        throw Error("libheif error " + std::to_string(e.code) + "/" + std::to_string(e.subcode));
}

template<class T, class F>
auto own(T* obj, F release) {
    if (!obj) throw Error("allocation failed");
    return std::unique_ptr<T, F>(obj, release);
}

int number(std::string_view s, int minimum, int maximum) {
    int value = 0;
    auto end = s.data() + s.size();
    auto result = std::from_chars(s.data(), end, value);
    if (result.ec != std::errc() || result.ptr != end || value < minimum || value > maximum)
        throw Error("invalid number");
    return value;
}

Bytes input(size_t size) {
    struct stat st{};
    if (fstat(STDIN_FILENO, &st) || !S_ISREG(st.st_mode) || st.st_size != off_t(size))
        throw Error("expected a regular file with tight RGB8 and half-size gain samples");
    Bytes bytes(size);
    if (std::fread(bytes.data(), 1, size, stdin) != size) throw Error("incomplete input");
    return bytes;
}

void be32(Bytes& dst, uint32_t n) {
    for (auto k : {24,16,8,0}) dst.push_back(uint8_t(n >> k));
}

void add_tmap(heif_context* ctx, heif_item_id base, heif_item_id gain,
              int w, int h, int channels) {
    Bytes metadata(5, 0);
    metadata.push_back(channels == 1 ? 0x40 : 0xc0); // apply gain in base primaries
    auto fraction = [&](uint32_t n, uint32_t d) {
        be32(metadata, n);
        be32(metadata, d);
    };
    fraction(0, 1);
    fraction(2, 1);
    for (int i = 0; i < channels; ++i) {
        fraction(0, 1);
        fraction(2, 1);
        fraction(1, 1);
        fraction(1, 64);
        fraction(1, 64);
    }
    heif_item_id tmap = 0;
    check(heif_context_add_item(ctx, "tmap", metadata.data(), int(metadata.size()), &tmap));
    heif_item_id pair[] = {base, gain};
    check(heif_context_add_item_references(ctx, heif_fourcc('d','i','m','g'), tmap, pair, 2));
    Bytes dimensions(4, 0);
    be32(dimensions, w);
    be32(dimensions, h);
    check(heif_item_add_raw_property(ctx, tmap, heif_fourcc('i','s','p','e'), nullptr,
                                     dimensions.data(), dimensions.size(), 0, nullptr));
    const uint8_t nclx[] = {'n','c','l','x', 0,1, 0,13, 0,6, 0x80};
    check(heif_item_add_raw_property(ctx, tmap, heif_fourcc('c','o','l','r'), nullptr,
                                     nclx, sizeof(nclx), 0, nullptr));
    heif_context_add_compatible_brand(ctx, heif_fourcc('t','m','a','p'));
}

heif_error append(heif_context*, const void* ptr, size_t size, void* user) noexcept {
    try {
        auto& dst = *static_cast<Bytes*>(user);
        auto* src = static_cast<const uint8_t*>(ptr);
        if (size) dst.insert(dst.end(), src, src + size);
        return {heif_error_Ok, heif_suberror_Unspecified, nullptr};
    } catch (...) {
        return {heif_error_Encoding_error, heif_suberror_Unspecified, "memory writer failed"};
    }
}

Bytes encode(const Bytes& data, int workers, int width, int height, int channels, int q) {
    auto ctx = own(heif_context_alloc(), heif_context_free);
    const heif_encoder_descriptor* descriptor = nullptr;
    if (heif_get_encoder_descriptors(heif_compression_AV1, "aom", &descriptor, 1) != 1)
        throw Error("missing libaom encoder");
    heif_encoder* encoder = nullptr;
    check(heif_context_get_encoder(ctx.get(), descriptor, &encoder));
    auto codec = own(encoder, heif_encoder_release);
    check(heif_encoder_set_lossy_quality(encoder, q));
    check(heif_encoder_set_parameter_integer(encoder, "speed", 6));
    check(heif_encoder_set_parameter_integer(encoder, "threads", workers));
    // Match heif-avif's still-image tuning including the >=3.13 IQ branch.
    check(heif_encoder_set_parameter_string(encoder, "tune", "auto"));
    check(heif_encoder_set_parameter_boolean(encoder, "auto-tiles", 0));
    check(heif_encoder_set_parameter_boolean(encoder, "enable-intrabc", 1));
    // The plugin preserves monochrome with this setting.
    check(heif_encoder_set_parameter_string(encoder, "chroma", "420"));

    auto profile = own(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
    check(heif_nclx_color_profile_set_color_primaries(profile.get(), 1));
    check(heif_nclx_color_profile_set_transfer_characteristics(profile.get(), 13));
    check(heif_nclx_color_profile_set_matrix_coefficients(profile.get(), 6));
    profile->full_range_flag = 1;
    auto opts = own(heif_encoding_options_alloc(), heif_encoding_options_free);
    opts->output_nclx_profile = profile.get();
    opts->macOS_compatibility_workaround_no_nclx_profile = 0;
    int w = width / 2, h = height / 2;
    auto picture = [&](const uint8_t* src, size_t pitch, int components) {
        const bool mono = components == 1;
        auto channel = mono ? heif_channel_Y : heif_channel_interleaved;
        heif_image* img = nullptr;
        check(heif_image_create(w, h, mono ? heif_colorspace_monochrome : heif_colorspace_RGB,
                                mono ? heif_chroma_monochrome : heif_chroma_interleaved_RGB, &img));
        auto owned = own(img, heif_image_release);
        check(heif_image_add_plane_safe(img, channel, w, h, 8, heif_context_get_security_limits(ctx.get())));
        size_t stride = 0;
        auto dst = heif_image_get_plane2(img, channel, &stride);
        const size_t row = size_t(w) * components;
        if (!dst || stride < row) throw Error("invalid input plane");
        for (int y = 0; y < h; ++y)
            std::memcpy(dst + stride * y, src + pitch * y, row);
        check(heif_image_set_nclx_color_profile(img, profile.get()));
        return owned;
    };

    heif_image_handle* base = nullptr;
    check(heif_context_add_grid_image(ctx.get(), width, height, 2, 2, opts.get(), &base));
    auto grid = own(base, heif_image_handle_release);
    for (int y = 0; y < 2; ++y) {
        for (int x = 0; x < 2; ++x) {
            size_t pixel = size_t(y * h) * width + x * w;
            auto tile = picture(data.data() + 3 * pixel, size_t(width) * 3, 3);
            check(heif_context_add_image_tile(ctx.get(), base, x, y, tile.get(), encoder));
        }
    }
    heif_image_handle* gain = nullptr;
    {
        auto map = picture(data.data() + size_t(width) * height * 3, size_t(w) * channels, channels);
        check(heif_context_encode_image(ctx.get(), map.get(), encoder, opts.get(), &gain));
    }
    auto aux = own(gain, heif_image_handle_release);
    check(heif_context_set_primary_image(ctx.get(), base));
    add_tmap(ctx.get(), heif_image_handle_get_item_id(base), heif_image_handle_get_item_id(gain),
             width, height, channels);
    Bytes bytes;
    heif_writer writer{1, append};
    check(heif_context_write(ctx.get(), &writer, &bytes));
    if (bytes.empty()) throw Error("empty AVIF");
    return bytes;
}
} // namespace

int main(int argc, char** argv) try {
    if (argc != 7) throw Error("expected THREADS WIDTH HEIGHT CHANNELS QUALITY time|file");
    int workers = number(argv[1], 1, 64);
    int width = number(argv[2], 128, 65535), height = number(argv[3], 128, 65535);
    int channels = number(argv[4], 1, 3), quality = number(argv[5], 0, 100);
    std::string_view op = argv[6];
    size_t pixels = size_t(width) * height;
    if (pixels > 142606336 || width % 32 || height % 32 || channels == 2 ||
        (op != "time" && op != "file")) throw Error("unsupported layout or mode");
    if (std::strcmp(heif_get_version(), "1.23.7") || heif_get_version_number() != LIBHEIF_NUMERIC_VERSION)
        throw Error("expected libheif 1.23.7");
    check(heif_init(nullptr));
    auto raw = input(3 * pixels + pixels / 4 * channels);
    auto start = Clock::now();
    auto encoded = encode(raw, workers, width, height, channels, quality);
    auto elapsed = std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - start).count();
    heif_deinit();
    if (op == "time") std::cout << elapsed << " " << encoded.size() << "\n";
    else std::cout.write(reinterpret_cast<const char*>(encoded.data()), encoded.size());
    return std::cout ? 0 : 1;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
