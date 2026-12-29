// SPDX-License-Identifier: LGPL-3.0-or-later
// Time the two image API calls and the container work needed to get there.
// Gain ID, channel count and bit depths are known from untimed cross-reading.
// Do not charge the external C++ metadata parser or compositor to libheif.
#define main untimed_reference
#include "decode.cc"
#undef main

extern "C" void avif_meter_begin();
extern "C" void avif_meter_finish();

static void output(const Plane& image, int components) {
    size_t step = size_t(image.components) * (image.depth == 10 ? 2 : 1);
    for (int y = 0; y < image.h; ++y) {
        auto p = image.row(y);
        if (image.components == components) {
            emit(p, image.w * step);
        } else {
            // Only the validation stream needs monochrome expansion.
            if (step != 1 || components != 3) throw Error("unexpected gain layout");
            std::vector<uint8_t> line(size_t(image.w) * 3);
            for (int i = 0; i < image.w; ++i) std::fill_n(line.data()+3*i, 3, p[i]);
            emit(line.data(), line.size());
        }
    }
}

int main(int argc, char** argv) try {
    if (argc != 8) throw Error("threads alpha gain_id sets base_depth gain_depth pixels|time");
    int workers = std::stoi(argv[1]);
    bool alpha = std::stoi(argv[2]) != 0;
    Tmap m{};
    m.gain = std::stoul(argv[3]);
    m.sets = std::stoi(argv[4]);
    m.depth = std::stoi(argv[5]);
    int gain_depth = std::stoi(argv[6]);
    check(init_av1(nullptr));
    auto input = input_file();
    {
        avif_meter_begin();
        auto context = own(heif_context_alloc(), heif_context_free);
        heif_context_set_max_decoding_threads(context.get(), workers == 1 ? 0 : workers);
        check(heif_context_read_from_memory_without_copy(context.get(), input.data(),
                                                        input.size(), nullptr));
        heif_image_handle *base_handle = nullptr, *gain_handle = nullptr;
        check(heif_context_get_primary_image_handle(context.get(), &base_handle));
        auto base = own(base_handle, heif_image_handle_release);
        check(heif_context_get_image_handle(context.get(), m.gain, &gain_handle));
        auto gain = own(gain_handle, heif_image_handle_release);
        auto rgb = decode(base.get(), nullptr, Luma420::Standard, alpha);
        auto map = gain_plane(gain.get(), context.get(), m);
        avif_meter_finish();
        if (rgb.depth != m.depth || map.depth != gain_depth) throw Error("depth mismatch");
        if (!std::strcmp(argv[7], "pixels")) {
            output(rgb, alpha ? 4 : 3);
            output(map, m.sets);
        } else if (std::strcmp(argv[7], "time")) throw Error("mode");
    }
    heif_deinit();
    return std::fflush(stdout) != 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
