// SPDX-License-Identifier: LGPL-3.0-or-later
// Visible RGBA8 and duration of a single presentation pass, using libheif.
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>
#include <iostream>
#include <memory>
#include <stdexcept>

static void check(heif_error e) {
    if (e.code != heif_error_Ok) throw std::runtime_error(e.message);
}

template<class T, class Free>
static auto own(T* p, Free release) {
    if (!p) throw std::runtime_error("missing libheif object");
    return std::unique_ptr<T,Free>(p,release);
}

int main(int argc, char** argv) try {
    if (argc != 3 && argc != 4) throw std::runtime_error("expected sequence path, frame count and optional track ID");
    const int count = std::stoi(argv[2]);
    check(heif_init(nullptr));
    {
        auto ctx = own(heif_context_alloc(),heif_context_free);
        check(heif_context_read_from_file(ctx.get(),argv[1],nullptr));
        auto track = own(heif_context_get_track(ctx.get(),argc == 4 ? std::stoul(argv[3]) : 0), heif_track_release);
        auto options = own(heif_decoding_options_alloc(),heif_decoding_options_free);
        options->convert_hdr_to_8bit = 1;
        options->strict_decoding = 1;
        std::cout << heif_track_get_timescale(track.get()) << "\n";
        for (int n=0; n<count; ++n) {
            heif_image* img = nullptr;
            check(heif_track_decode_next_image(track.get(), &img, heif_colorspace_RGB,
                                               heif_chroma_interleaved_RGBA, options.get()));
            auto frame = own(img,heif_image_release);
            size_t stride = 0;
            auto rgba = heif_image_get_plane_readonly2(img,heif_channel_interleaved,&stride);
            const int w = heif_image_get_width(img,heif_channel_interleaved);
            const int h = heif_image_get_height(img,heif_channel_interleaved);
            if (!rgba || w<=0 || h<=0 || stride < size_t(w)*4 ||
                heif_image_get_chroma_format(img) != heif_chroma_interleaved_RGBA)
                throw std::runtime_error("unexpected output");
            std::cout << w << ' ' << h << ' ' << heif_image_get_duration(img) << "\n";
            for (int y=0; y<h; ++y)
                std::cout.write(reinterpret_cast<const char*>(rgba + stride*y),size_t(w)*4);
        }
    }
    heif_deinit();
    return !std::cout;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
