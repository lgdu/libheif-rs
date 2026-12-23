// SPDX-License-Identifier: LGPL-3.0-or-later
// Decode the synthetic fixture in run.py with libheif's public C API.
// The plane dump includes only visible bytes, with words in little endian.
#include <libheif/heif.h>

#include <algorithm>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

using Bytes = std::vector<uint8_t>;

static void require(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

static void check(heif_error e) {
    if (e.code != heif_error_Ok) throw std::runtime_error(e.message);
}

template<class T, class Free> static auto own(T* p, Free release) {
    require(p != nullptr, "missing libheif object");
    return std::unique_ptr<T, Free>(p, release);
}

static void plane(Bytes& out, const heif_image* img, heif_channel ch,
                  int depth, int components = 1) {
    require(heif_image_get_bits_per_pixel_range(img, ch) == depth, "plane depth");
    size_t stride;
    auto* p = heif_image_get_plane_readonly2(img, ch, &stride);
    const int w = heif_image_get_width(img, ch), h = heif_image_get_height(img, ch);
    require(p && w > 0 && h > 0 && w <= 64 && h <= 64, "plane geometry");
    const size_t row = size_t(w) * components * (depth > 8 ? 2 : 1);
    require(row <= stride, "plane stride");
    for (int y = 0; y < h; ++y) out.insert(out.end(), p + y * stride, p + y * stride + row);
}

static Bytes pixels(const heif_image* img, heif_chroma format, int depth, int alpha) {
    Bytes out;
    if (format == heif_chroma_undefined) {
        plane(out, img, heif_channel_Y, depth);
        if (heif_image_get_chroma_format(img) != heif_chroma_monochrome) {
            plane(out, img, heif_channel_Cb, depth);
            plane(out, img, heif_channel_Cr, depth);
        }
        plane(out, img, heif_channel_Alpha, alpha);
    } else {
        require(heif_image_get_chroma_format(img) == format, "packed format");
        const int bits = format == heif_chroma_interleaved_RGBA ? 8 : std::max(10, depth);
        plane(out, img, heif_channel_interleaved, bits, 4);
    }
    return out;
}

int main(int argc, char** argv) try {
    require(argc == 5, "expected codec, colour depth, alpha depth and prem flag");
    const uint16_t one = 1;
    require(*reinterpret_cast<const uint8_t*>(&one) == 1, "little-endian host required");
    require(std::strcmp(heif_get_version(), "1.23.7") == 0 &&
            heif_get_version_number() == LIBHEIF_NUMERIC_VERSION, "expected libheif 1.23.7");
    const int depth = std::stoi(argv[2]), alpha = std::stoi(argv[3]);
    const bool prem = std::stoi(argv[4]) != 0;
    check(heif_init(nullptr));
    {
        auto ctx = own(heif_context_alloc(), heif_context_free);
        heif_context_set_max_decoding_threads(ctx.get(), 0);
        check(heif_context_read_from_file(ctx.get(), "input.heif", nullptr));
        heif_image_handle* raw = nullptr;
        check(heif_context_get_primary_image_handle(ctx.get(), &raw));
        auto handle = own(raw, heif_image_handle_release);
        require(heif_image_handle_has_alpha_channel(raw) &&
                bool(heif_image_handle_is_premultiplied_alpha(raw)) == prem, "handle alpha flag");
        auto options = own(heif_decoding_options_alloc(), heif_decoding_options_free);
        options->strict_decoding = 1;
        options->num_codec_threads = 1;
        options->decoder_id = std::string(argv[1]) == "avif" ? "dav1d" : "libde265";
        auto decode = [&](heif_chroma format, const char* name) {
            bool native = format == heif_chroma_undefined;
            options->output_image_nclx_profile_passthrough = native;
            heif_image* img = nullptr;
            check(heif_decode_image(raw, &img, native ? heif_colorspace_undefined : heif_colorspace_RGB,
                                    format, options.get()));
            auto image = own(img, heif_image_release);
            require(bool(heif_image_is_premultiplied_alpha(img)) == prem, "decoded alpha flag");
            const Bytes before = pixels(img, format, depth, alpha);
            // This setter changes a flag. It does not multiply or divide colour samples.
            heif_image_set_premultiplied_alpha(img, !prem);
            require(bool(heif_image_is_premultiplied_alpha(img)) != prem &&
                    before == pixels(img, format, depth, alpha), "unexpected setter behaviour");
            std::ofstream file(std::string(name) + ".ref", std::ios::binary);
            file.exceptions(std::ios::failbit | std::ios::badbit);
            file.write(reinterpret_cast<const char*>(before.data()), before.size());
            file.close();
        };
        decode(heif_chroma_undefined, "native");
        decode(heif_chroma_interleaved_RRGGBBAA_LE, "le");
        decode(heif_chroma_interleaved_RRGGBBAA_BE, "be");
        if (depth == 8) decode(heif_chroma_interleaved_RGBA, "rgba");
    }
    heif_deinit();
    return 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
