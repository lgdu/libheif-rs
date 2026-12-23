// SPDX-License-Identifier: LGPL-3.0-or-later
// One batch of collection queries. Link against either the time or heap build.
#include "meter.h"
#include <libheif/heif.h>

#include <charconv>
#include <cstring>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <vector>

namespace {
using Bytes = std::vector<uint8_t>;
constexpr int capacity = 1000;

struct Record {
    int thumbnails, alpha, depth, other;
};

struct Index {
    heif_item_id primary;
    int count;
    heif_item_id ids[capacity];
    Record records[capacity];
};

void check(heif_error error) {
    if (error.code != heif_error_Ok) throw std::runtime_error("libheif index query failed");
}

struct Library {
    Library() {
        if (std::strcmp(heif_get_version(), "1.23.7") != 0 ||
            heif_get_version_number() != LIBHEIF_NUMERIC_VERSION) {
            throw std::runtime_error("expected libheif 1.23.7 headers and runtime");
        }
        check(heif_init(nullptr));
    }
    ~Library() { heif_deinit(); }
};

Bytes read_input(const char* path) {
    std::ifstream file(path, std::ios::binary | std::ios::ate);
    const std::streamoff size = file.tellg();
    if (size <= 0 || static_cast<uintmax_t>(size) > Bytes{}.max_size()) {
        throw std::runtime_error("invalid input file size");
    }
    Bytes data(static_cast<size_t>(size));
    if (!file.seekg(0).read(reinterpret_cast<char*>(data.data()), size)) {
        throw std::runtime_error("cannot read input");
    }
    return data;
}

void query(const Bytes& data, Index& out) {
    std::unique_ptr<heif_context, decltype(&heif_context_free)> ctx(
        heif_context_alloc(), heif_context_free);
    if (!ctx) throw std::runtime_error("context allocation failed");
    check(heif_context_read_from_memory_without_copy(ctx.get(), data.data(), data.size(), nullptr));
    check(heif_context_get_primary_image_ID(ctx.get(), &out.primary));
    out.count = heif_context_get_number_of_top_level_images(ctx.get());
    if (out.count < 1 || out.count > capacity ||
        heif_context_get_list_of_top_level_image_IDs(ctx.get(), out.ids, capacity) != out.count) {
        throw std::runtime_error("invalid top-level image count");
    }
    constexpr int filter = LIBHEIF_AUX_IMAGE_FILTER_OMIT_ALPHA | LIBHEIF_AUX_IMAGE_FILTER_OMIT_DEPTH;
    for (int i = 0; i < out.count; ++i) {
        heif_image_handle* handle = nullptr;
        check(heif_context_get_image_handle(ctx.get(), out.ids[i], &handle));
        out.records[i] = {
            heif_image_handle_get_number_of_thumbnails(handle),
            heif_image_handle_has_alpha_channel(handle) != 0,
            heif_image_handle_get_number_of_depth_images(handle),
            heif_image_handle_get_number_of_auxiliary_images(handle, filter),
        };
        heif_image_handle_release(handle);
    }
}
} // namespace

int main(int argc, char** argv) try {
    if (argc != 3) throw std::runtime_error("expected FILE ITERATIONS");
    unsigned iterations = 0;
    const char* end = argv[2] + std::strlen(argv[2]);
    const auto parsed = std::from_chars(argv[2], end, iterations);
    if (parsed.ec != std::errc{} || parsed.ptr != end || !iterations) {
        throw std::runtime_error("expected positive iteration count");
    }
    const auto data = read_input(argv[1]);
    Library init;
    Index result;
    for (int i = 0; i < 2; ++i) query(data, result);

    meter::start();
    const auto start = meter::Clock::now();
    for (unsigned i = 0; i < iterations; ++i) query(data, result);
    const auto elapsed = meter::Clock::now() - start;
    meter::stop();

    const auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(elapsed).count();
    const auto stats = meter::stats();
    if (ns <= 0 || stats.invalid || stats.calls || stats.caller_ns) {
        throw std::runtime_error("invalid index measurement");
    }
    std::cout << ns << ' ' << stats.peak_bytes << ' ' << stats.allocations
              << ' ' << result.primary << ' ' << result.count;
    for (int i = 0; i < result.count; ++i) {
        const auto& row = result.records[i];
        std::cout << ' ' << result.ids[i] << ' ' << row.thumbnails << ' ' << row.alpha
                  << ' ' << row.depth << ' ' << row.other;
    }
    std::cout << std::endl;
    return std::cout ? 0 : 1;
} catch (const std::exception& ex) {
    std::cerr << ex.what() << '\n';
    return 1;
}
