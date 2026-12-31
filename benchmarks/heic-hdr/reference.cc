// SPDX-License-Identifier: LGPL-3.0-or-later
// End-to-end reference worker. libheif 1.23.7 exposes the auxiliary
// image and its XMP. The application supplies the Apple map compositor.
#include <libheif/heif.h>
#include <libheif/heif_metadata.h>
#include <libheif/heif_properties.h>
#include <algorithm>
#include <array>
#include <charconv>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string_view>
#include <sys/stat.h>
#include <thread>
#include <unistd.h>
#include <vector>

#ifdef HEIF_HEIC_METER
extern "C" void heic_meter_begin();
extern "C" void heic_meter_finish();
#endif

namespace {
using Clock = std::chrono::steady_clock;
using Error = std::runtime_error;
using Handle = std::unique_ptr<heif_image_handle, decltype(&heif_image_handle_release)>;
using Image = std::unique_ptr<heif_image, decltype(&heif_image_release)>;

void check(heif_error e) {
    if (e.code != heif_error_Ok) throw Error(e.message);
}

template<class T, class F>
auto own(T* data, F release) {
    if (!data) throw Error("allocation failed");
    return std::unique_ptr<T, F>(data, release);
}

std::vector<uint8_t> input_file() {
    struct stat st{};
    if (fstat(STDIN_FILENO, &st) || !S_ISREG(st.st_mode) ||
        st.st_size <= 0 || st.st_size > 256 * 1024 * 1024) {
        throw Error("expected nonempty regular input up to 256 MiB");
    }
    std::vector<uint8_t> data(static_cast<size_t>(st.st_size));
    if (std::fread(data.data(), 1, data.size(), stdin) != data.size())
        throw Error("incomplete input");
    return data;
}

Handle gain_map(heif_image_handle* main) {
    auto n = heif_image_handle_get_number_of_auxiliary_images(main, 0);
    if (n <= 0) throw Error("no auxiliary image");
    std::vector<heif_item_id> ids(n);
    if (heif_image_handle_get_list_of_auxiliary_image_IDs(main, 0, ids.data(), n) != n)
        throw Error("inconsistent auxiliary count");
    Handle result(nullptr, heif_image_handle_release);
    for (auto id : ids) {
        heif_image_handle* child = nullptr;
        check(heif_image_handle_get_auxiliary_image_handle(main, id, &child));
        auto aux = own(child, heif_image_handle_release);
        const char* type = nullptr;
        check(heif_image_handle_get_auxiliary_type(child, &type));
        bool gain = type && !std::strcmp(type, "urn:com:apple:photo:2020:aux:hdrgainmap");
        heif_image_handle_release_auxiliary_type(child, &type);
        if (!gain) continue;
        if (result) throw Error("multiple Apple gain maps");
        result = std::move(aux);
    }
    if (!result) throw Error("no Apple gain map");
    return result;
}

// Corpus-specific XMP reader. Only parse the known Apple 0.2.0.0 element
// form in the metadata attached to this auxiliary image, never the file as a whole.
float headroom(heif_image_handle* aux) {
    auto n = heif_image_handle_get_number_of_metadata_blocks(aux, "mime");
    if (n <= 0) throw Error("missing XMP");
    std::vector<heif_item_id> ids(n);
    if (heif_image_handle_get_list_of_metadata_block_IDs(aux, "mime", ids.data(), n) != n)
        throw Error("inconsistent metadata count");
    constexpr std::string_view tag = "<HDRGainMap:HDRGainMapHeadroom>";
    constexpr std::string_view end = "</HDRGainMap:HDRGainMapHeadroom>";
    float result = 0;
    for (auto id : ids) {
        const char* type = heif_image_handle_get_metadata_content_type(aux, id);
        if (!type || std::strcmp(type, "application/rdf+xml")) continue;
        size_t size = heif_image_handle_get_metadata_size(aux, id);
        if (!size || size > 1024 * 1024) throw Error("unexpected XMP length");
        std::string xmp(size, '\0');
        check(heif_image_handle_get_metadata(aux, id, xmp.data()));
        auto start = xmp.find(tag);
        if (start == std::string::npos) continue;
        start += tag.size();
        auto stop = xmp.find(end, start);
        if (result != 0 || stop == std::string::npos || xmp.find(tag, start) != std::string::npos ||
            xmp.find("xmlns:HDRGainMap=\"http://ns.apple.com/HDRGainMap/1.0/\"") == std::string::npos ||
            xmp.find("<HDRGainMap:HDRGainMapVersion>131072</HDRGainMap:HDRGainMapVersion>") == std::string::npos)
            throw Error("unexpected Apple XMP");
        auto parsed = std::from_chars(xmp.data() + start, xmp.data() + stop, result);
        if (parsed.ec != std::errc() || parsed.ptr != xmp.data() + stop ||
            !(result >= 1 && result <= 256))
            throw Error("invalid headroom");
    }
    if (!result) throw Error("missing gain map headroom");
    return result;
}

struct Plane {
    Image image;
    const uint8_t* bytes;
    int w, h;
    size_t stride;
    const uint8_t* row(int y) const { return bytes + stride * y; }
};

Plane decode(heif_image_handle* handle, bool map, bool stored = false) {
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->decoder_id = "libde265";
    opts->num_codec_threads = 1;
    opts->ignore_transformations = stored;
    opts->strict_decoding = 1;
    if (map) opts->output_image_nclx_profile_passthrough = 1;
    heif_image* decoded = nullptr;
    check(heif_decode_image(handle, &decoded,
                            map ? heif_colorspace_undefined : heif_colorspace_RGB,
                            map ? heif_chroma_undefined : heif_chroma_interleaved_RGB, opts.get()));
    auto image = own(decoded, heif_image_release);
    auto channel = map ? heif_channel_Y : heif_channel_interleaved;
    int w = heif_image_get_width(decoded, channel);
    int h = heif_image_get_height(decoded, channel);
    size_t stride = 0;
    auto pixels = heif_image_get_plane_readonly2(decoded, channel, &stride);
    if (!pixels || w <= 0 || h <= 0 || uint64_t(w) * h > 142606336 ||
        stride < size_t(w) * (map ? 1 : 3) ||
        heif_image_get_chroma_format(decoded) !=
            (map ? heif_chroma_monochrome : heif_chroma_interleaved_RGB) ||
        heif_image_get_bits_per_pixel(decoded, channel) != (map ? 8 : 24) ||
        heif_image_get_bits_per_pixel_range(decoded, channel) != 8)
        throw Error("unexpected decoded layout");
    return {std::move(image), pixels, w, h, stride};
}

struct Tables {
    std::array<float, 256> rgb;
    std::array<float, 4081> multiplier;

    explicit Tables(double headroom) {
        for (size_t i = 0; i < rgb.size(); ++i) {
            double x = i / 255.0;
            rgb[i] = float(x <= 0.04045 ? x / 12.92 : std::pow((x + .055) / 1.055, 2.4));
        }
        for (size_t i = 0; i < multiplier.size(); ++i) {
            double x = i / 4080.0;
            double gain = x < .081 ? x / 4.5 : std::pow((x + .099) / 1.099, 1.0 / .45);
            multiplier[i] = float((65535.0 / headroom) * (1.0 + (headroom - 1.0) * gain));
        }
    }
    void pixel(const uint8_t* src, uint16_t* dst, int index) const {
        float factor = multiplier[index];
        for (int c = 0; c < 3; ++c)
            dst[c] = static_cast<uint16_t>(rgb[src[c]] * factor + 0.5f);
    }
};

// Full headroom linear RGB16, one unit encoded as 65535 / headroom.
// Interpolate Y8 in its encoded space at pixel centres. For 2x in each
// axis, weights of (1,3) and (3,1) keep an exact integer LUT index.
std::unique_ptr<uint16_t[]> composite(const Plane& rgb, const Plane& map,
                                      float range, int workers) {
    if (rgb.w != 2 * map.w || rgb.h != 2 * map.h)
        throw Error("expected half-size gain map");
    Tables lut(range);
    auto result = std::unique_ptr<uint16_t[]>(new uint16_t[size_t(rgb.w) * rgb.h * 3]);
    auto run = [&](int job) {
        for (int y = rgb.h * job / workers; y < rgb.h * (job + 1) / workers; ++y) {
            auto dst = result.get() + size_t(y) * rgb.w * 3;
            const auto src = rgb.row(y);
            const auto mid = map.row(y / 2);
            const auto side = map.row(std::clamp(y / 2 + (y % 2 ? 1 : -1), 0, map.h - 1));
            auto vertical = [&](int x) { return 3 * mid[x] + side[x]; };
            int center = vertical(0), left = center;
            for (int x = 0; x < map.w; ++x) {
                int right = x + 1 < map.w ? vertical(x + 1) : center;
                lut.pixel(src + 6*x,     dst + 6*x,     3 * center + left);
                lut.pixel(src + 6*x + 3, dst + 6*x + 3, 3 * center + right);
                left = center;
                center = right;
            }
        }
    };
    std::vector<std::thread> pool;
    pool.reserve(workers - 1);
    try {
        for (int i = 1; i < workers; ++i) pool.emplace_back(run, i);
    } catch (...) {
        for (auto& t : pool) t.join();
        throw;
    }
    run(0);
    for (auto& t : pool) t.join();
    return result;
}

void emit(const void* data, size_t bytes) {
    if (std::fwrite(data, 1, bytes, stdout) != bytes) throw Error("output failed");
}

// Local rotation oracle. Metadata and pixels go into a pipe consumed by
// orientation.py. They must never be included in published reports.
#ifndef HEIF_HEIC_METER
void packet(heif_image_handle* h, const char* type) {
    int n = heif_image_handle_get_number_of_metadata_blocks(h, type);
    if (n < 1 || n > 32) throw Error("unexpected metadata count");
    std::vector<heif_item_id> ids(n);
    if (heif_image_handle_get_list_of_metadata_block_IDs(h, type, ids.data(), n) != n)
        throw Error("inconsistent metadata list");
    bool found = false;
    for (auto id : ids) {
        if (!std::strcmp(type, "mime")) {
            auto content = heif_image_handle_get_metadata_content_type(h, id);
            if (!content || std::strcmp(content, "application/rdf+xml")) continue;
        }
        auto size = heif_image_handle_get_metadata_size(h, id);
        if (found || !size || size > 1024 * 1024) throw Error("ambiguous or large packet");
        std::vector<uint8_t> data(size);
        check(heif_image_handle_get_metadata(h, id, data.data()));
        std::printf("%zu\n", size);
        emit(data.data(), data.size());
        found = true;
    }
    if (!found) throw Error("missing metadata");
}

void planes(heif_context* ctx, heif_image_handle* h, bool gain) {
    auto id = heif_image_handle_get_item_id(h);
    auto n = heif_item_get_transformation_properties(ctx, id, nullptr, 0);
    if (n < 0 || n > 32) throw Error("unexpected transform count");
    std::vector<heif_property_id> ids(n);
    if (n && heif_item_get_transformation_properties(ctx, id, ids.data(), n) != n)
        throw Error("inconsistent transformation list");
    for (auto p : ids) {
        switch (heif_item_get_property_type(ctx, id, p)) {
        case heif_item_property_type_transform_mirror:
            std::printf("m%d ", int(heif_item_get_property_transform_mirror(ctx, id, p)));
            break;
        case heif_item_property_type_transform_rotation:
            std::printf("r%d ", heif_item_get_property_transform_rotation_ccw(ctx, id, p));
            break;
        default: throw Error("unexpected crop");
        }
    }
    std::putchar('\n');
    for (auto stored : {true, false}) {
        auto image = decode(h, gain, stored);
        std::printf("%d %d\n", image.w, image.h);
        for (int y=0; y<image.h; ++y) emit(image.row(y), size_t(image.w) * (gain ? 1 : 3));
    }
}
#endif

void run(int workers, std::string_view mode) {
    auto input = input_file();
#ifdef HEIF_HEIC_METER
    heic_meter_begin();
#else
    const auto start = Clock::now();
#endif
    auto context = own(heif_context_alloc(), heif_context_free);
    if (workers == 1) heif_context_set_max_decoding_threads(context.get(), 0);
    check(heif_context_read_from_memory_without_copy(context.get(), input.data(),
                                                     input.size(), nullptr));
    heif_image_handle* raw = nullptr;
    check(heif_context_get_primary_image_handle(context.get(), &raw));
    auto base = own(raw, heif_image_handle_release);
    if (heif_image_handle_has_alpha_channel(raw) ||
        heif_image_handle_get_luma_bits_per_pixel(raw) != 8)
        throw Error("expected opaque RGB8 source");
    if (mode == "rgb") {
        auto rgb = decode(raw, false);
        for (int y = 0; y < rgb.h; ++y) emit(rgb.row(y), 3 * rgb.w);
        return;
    }

    auto aux = gain_map(raw);
#ifdef HEIF_HEIC_METER
    // No application-side XML processing or HDR mapping in the library
    // comparison. Validate the same visible layers outside the timed span.
    auto rgb = decode(raw, false);
    auto map = decode(aux.get(), true);
    heic_meter_finish();
    if (mode == "hdr") {
        for (int y = 0; y < map.h; ++y) emit(map.row(y), map.w);
        for (int y = 0; y < rgb.h; ++y) emit(rgb.row(y), 3 * rgb.w);
    } else if (mode != "time") throw Error("expected hdr|time for layer checks");
#else
    if (mode == "orientation") {
        packet(raw, "Exif");
        packet(aux.get(), "mime");
        planes(context.get(), raw, false);
        planes(context.get(), aux.get(), true);
        return;
    }
    float range = headroom(aux.get());
    if (mode == "map") {
        auto map = decode(aux.get(), true);
        std::fprintf(stderr, "%d %d %.9g\n", map.w, map.h, double(range));
        for (int y = 0; y < map.h; ++y) emit(map.row(y), map.w);
        return;
    }
    auto rgb = decode(raw, false);
    auto map = decode(aux.get(), true);
    auto hdr = composite(rgb, map, range, workers);
    const auto stop = Clock::now();
    auto bytes = size_t(rgb.w) * rgb.h * 6;
    if (mode == "hdr") {
        emit(hdr.get(), bytes);
    } else {
        auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(stop - start).count();
        std::cout << rgb.w << ' ' << rgb.h << ' ' << bytes << ' ' << ns << '\n';
    }
#endif
}
} // namespace

int main(int argc, char** argv) try {
    const uint16_t test = 1;
    if (*reinterpret_cast<const uint8_t*>(&test) != 1) throw Error("little endian required");
    if (argc != 3) throw Error("expected 1|4 time|rgb|map|hdr|orientation");
    std::string_view n(argv[1]), mode(argv[2]);
    if ((n != "1" && n != "4") ||
        (mode != "time" && mode != "hdr" && mode != "map" && mode != "rgb" && mode != "orientation"))
        throw Error("invalid argument");
    check(heif_init(nullptr));
    run(n == "1" ? 1 : 4, mode);
    heif_deinit();
    if (std::fflush(stdout)) throw Error("flush failed");
    return 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
