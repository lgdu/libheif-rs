// SPDX-License-Identifier: LGPL-3.0-or-later
#include <libheif/heif.h>
#include <cstdint>
#include <iostream>
#include <iterator>
#include <memory>
#include <stdexcept>
#include <string_view>
#include <vector>

static void check(heif_error err) {
    if (err.code != heif_error_Ok) throw std::runtime_error(err.message);
}

template<typename T> void emit(T x) {
    std::cout.write(reinterpret_cast<const char*>(&x), sizeof x);
}

static void vectors() {
    static_assert(sizeof(float) == 4 && sizeof(double) == 8);
    const uint32_t maxima[] = {49999, 50000, 100000000, 100000001, UINT32_MAX};
    for (uint32_t i = 0; i <= UINT16_MAX; ++i) {
        const auto n = static_cast<uint16_t>(i);
        const heif_mastering_display_colour_volume raw{
            {n, 5, 37000}, {n, 5, 42000}, n, n, i < 5 ? maxima[i] : i * 1525, i
        };
        heif_decoded_mastering_display_colour_volume d{};
        check(heif_mastering_display_colour_volume_decode(&raw, &d));
        for (auto x : d.display_primaries_x) emit(x);
        for (auto y : d.display_primaries_y) emit(y);
        emit(d.white_point_x);
        emit(d.white_point_y);
        emit(d.max_display_mastering_luminance);
        emit(d.min_display_mastering_luminance);
    }
}

static void primary() {
    const std::vector<char> data(std::istreambuf_iterator<char>{std::cin}, {});
    std::unique_ptr<heif_context, decltype(&heif_context_free)> ctx(
        heif_context_alloc(), heif_context_free);
    if (!ctx) throw std::bad_alloc();
    check(heif_context_read_from_memory_without_copy(ctx.get(), data.data(), data.size(), nullptr));
    heif_image_handle* handle = nullptr;
    check(heif_context_get_primary_image_handle(ctx.get(), &handle));
    std::unique_ptr<heif_image_handle, decltype(&heif_image_handle_release)> owner(
        handle, heif_image_handle_release);
    heif_content_light_level c{};
    heif_mastering_display_colour_volume v{};
    const int clli = heif_image_handle_get_content_light_level(handle, &c);
    const int mdcv = heif_image_handle_get_mastering_display_colour_volume(handle, &v);
    if (heif_image_handle_has_content_light_level(handle) != clli ||
        heif_image_handle_has_mastering_display_colour_volume(handle) != mdcv)
        throw std::runtime_error("inconsistent presence flags");
    std::cout << clli << ' ' << mdcv;
    if (clli) std::cout << ' ' << c.max_content_light_level << ' ' << c.max_pic_average_light_level;
    if (mdcv) {
        for (auto x : v.display_primaries_x) std::cout << ' ' << x;
        for (auto y : v.display_primaries_y) std::cout << ' ' << y;
        std::cout << ' ' << v.white_point_x << ' ' << v.white_point_y
                  << ' ' << v.max_display_mastering_luminance << ' ' << v.min_display_mastering_luminance;
    }
    std::cout << '\n';
}

int main(int argc, char** argv) try {
    if (std::string_view(heif_get_version()) != "1.23.7")
        throw std::runtime_error("expected libheif 1.23.7");
    check(heif_init(nullptr));
    if (argc == 2 && std::string_view(argv[1]) == "vectors") vectors();
    else primary();
    heif_deinit();
    return std::cout.flush() ? 0 : 1;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
