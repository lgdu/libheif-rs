// SPDX-License-Identifier: LGPL-3.0-or-later
// Decode the same synthetic file to RGBA and directly to composited RGB
// via the public libheif 1.23.7 API. Do not reimplement the composite here.
#include <libheif/heif.h>
#include "color-conversion/alpha.h"
#include "image/pixelimage.h"
#include <vector>
#include <cstring>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>

static void require(bool condition, const char* message) {
    if (!condition) throw std::runtime_error(message);
}

static void check(heif_error e) {
    if (e.code != heif_error_Ok) throw std::runtime_error(e.message);
}

template<typename T, typename Free> static auto own(T* object, Free release) {
    require(object, "missing libheif object");
    return std::unique_ptr<T, Free>(object, release);
}

// Exercise the exact upstream operator on decoded RGB planes, isolating it
// from planner choices such as compositing at the source chroma sampling.
template<class Pixel>
static void flatten(heif_image* rgba, const heif_decoding_options& opt, int bits,
                    const std::string& name) {
    constexpr heif_channel channels[] = {heif_channel_R, heif_channel_G, heif_channel_B, heif_channel_Alpha};
    const auto* limits = heif_get_global_security_limits();
    auto input = std::make_shared<HeifPixelImage>();
    input->create(64, 64, heif_colorspace_RGB, heif_chroma_444);
    input->set_premultiplied_alpha(heif_image_is_premultiplied_alpha(rgba));
    size_t src_stride;
    const auto* src = heif_image_get_plane_readonly2(rgba, heif_channel_interleaved, &src_stride);
    for (unsigned c = 0; c < 4; ++c) {
        if (input->add_channel(channels[c], 64, 64, bits, limits))
            throw std::runtime_error("RGB channel allocation");
        size_t stride;
        auto* dst = input->get_channel_memory(channels[c], &stride);
        for (unsigned y = 0; y < 64; ++y)
            for (unsigned x = 0; x < 64; ++x)
                std::memcpy(dst + y*stride + x*sizeof(Pixel),
                            src + y*src_stride + (4*x + c)*sizeof(Pixel), sizeof(Pixel));
    }

    auto state = ColorState::from_image_planes(*input);
    auto target = state;
    target.bits_per_pixel_alpha = 0;
    Op_flatten_alpha_plane<Pixel> op;
    auto out = op.convert_colorspace(input, state, target, opt.color_conversion_options,
                                     *opt.color_conversion_options_ext, limits);
    require(bool(out) && !(*out)->has_alpha(), "RGB operator");
    std::vector<uint8_t> packed(64*64*3*sizeof(Pixel));
    for (unsigned c = 0; c < 3; ++c) {
        size_t stride;
        const auto* plane = (*out)->get_channel_memory(channels[c], &stride);
        require(plane && stride >= 64 * sizeof(Pixel), "output stride");
        for (unsigned y = 0; y < 64; ++y)
            for (unsigned x = 0; x < 64; ++x)
                std::memcpy(&packed[(3*(y*64 + x) + c)*sizeof(Pixel)],
                            plane + y*stride + x*sizeof(Pixel), sizeof(Pixel));
    }
    std::ofstream file(name + ".op", std::ios::binary);
    file.exceptions(std::ios::badbit | std::ios::failbit);
    file.write(reinterpret_cast<const char*>(packed.data()), packed.size());
    file.close();
}

int main(int argc, char** argv) try {
    require(argc == 4, "expected codec, bit depth and prem flag");
    require(!std::strcmp(heif_get_version(), "1.23.7") &&
            heif_get_version_number() == LIBHEIF_NUMERIC_VERSION, "expected libheif 1.23.7");
    const int bits = std::stoi(argv[2]);
    const bool prem = std::stoi(argv[3]) != 0;
    check(heif_init(nullptr));
    {
        auto ctx = own(heif_context_alloc(), heif_context_free);
        heif_context_set_max_decoding_threads(ctx.get(), 0);
        check(heif_context_read_from_file(ctx.get(), "input.heif", nullptr));
        heif_image_handle* raw = nullptr;
        check(heif_context_get_primary_image_handle(ctx.get(), &raw));
        auto handle = own(raw, heif_image_handle_release);
        require(heif_image_handle_has_alpha_channel(raw) &&
                bool(heif_image_handle_is_premultiplied_alpha(raw)) == prem, "alpha association");
        auto ext = own(heif_color_conversion_options_ext_alloc(), heif_color_conversion_options_ext_free);
        auto opt = own(heif_decoding_options_alloc(), heif_decoding_options_free);
        opt->strict_decoding = 1;
        opt->num_codec_threads = 1;
        opt->decoder_id = std::string(argv[1]) == "avif" ? "dav1d" : "libde265";
        opt->color_conversion_options_ext = ext.get();

        std::unique_ptr<heif_image, decltype(&heif_image_release)> input(nullptr, heif_image_release);
        auto decode = [&](const std::string& name, bool rgba) {
            heif_image* image = nullptr;
            const auto fmt = bits == 8
                ? (rgba ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB)
                : (rgba ? heif_chroma_interleaved_RRGGBBAA_LE : heif_chroma_interleaved_RRGGBB_LE);
            check(heif_decode_image(raw, &image, heif_colorspace_RGB, fmt, opt.get()));
            auto guard = own(image, heif_image_release);
            constexpr heif_channel plane = heif_channel_interleaved;
            require(heif_image_get_chroma_format(image) == fmt &&
                    heif_image_get_bits_per_pixel_range(image, plane) == bits &&
                    heif_image_get_width(image, plane) == 64 &&
                    heif_image_get_height(image, plane) == 64, "unexpected pixel layout");
            size_t stride;
            auto* p = heif_image_get_plane_readonly2(image, plane, &stride);
            const size_t row = 64 * (rgba ? 4 : 3) * (bits == 8 ? 1 : 2);
            require(p && stride >= row, "pixel stride");
            std::ofstream out(name + ".ref", std::ios::binary);
            out.exceptions(std::ios::badbit | std::ios::failbit);
            for (int y = 0; y < 64; ++y)
                out.write(reinterpret_cast<const char*>(p + y * stride), row);
            out.close();
            if (rgba) {
                require(bool(heif_image_is_premultiplied_alpha(image)) == prem, "decoded prem flag");
                input = std::move(guard);
            } else if (ext->alpha_composition_mode == heif_alpha_composition_mode_none) {
                return;
            } else if (bits == 8) {
                flatten<uint8_t>(input.get(), *opt, bits, name);
            } else {
                flatten<uint16_t>(input.get(), *opt, bits, name);
            }
        };

        decode("input", true);
        decode("none", false);
        ext->alpha_composition_mode = heif_alpha_composition_mode_checkerboard;
        decode("default", false);
        ext->background_red = 0xf139;
        ext->background_green = 0x9401;
        ext->background_blue = 0x1017;
        ext->secondary_background_red = 0x03d2;
        ext->secondary_background_green = 0x46ac;
        ext->secondary_background_blue = 0xffff;
        ext->checkerboard_square_size = 7;
        decode("checker", false);
        ext->checkerboard_square_size = 0;
        decode("zero", false);
        ext->alpha_composition_mode = heif_alpha_composition_mode_solid_color;
        ext->checkerboard_square_size = 3;
        decode("solid", false);
    }
    heif_deinit();
    return 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
