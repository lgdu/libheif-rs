// SPDX-License-Identifier: LGPL-3.0-or-later
// Read the synthetic Apple fixtures using only the public C API. Export
// unmodified components for the independent linear-light calculation.
#include <libheif/heif.h>

#include <cstring>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>

static void require(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

static void check(heif_error e) {
    if (e.code != heif_error_Ok) throw std::runtime_error(e.message);
}

template<class T, class Free> static auto own(T* p, Free release) {
    require(p, "missing libheif object");
    return std::unique_ptr<T, Free>(p, release);
}

int main(int argc, char** argv) try {
    require(argc == 5, "expected width, height, alpha depth and prem flag");
    require(!std::strcmp(heif_get_version(), "1.23.7") &&
            heif_get_version_number() == LIBHEIF_NUMERIC_VERSION, "expected libheif 1.23.7");
    const int w = std::stoi(argv[1]), h = std::stoi(argv[2]), bits = std::stoi(argv[3]);
    const bool prem = std::stoi(argv[4]) != 0;
    check(heif_init(nullptr));
    {
        auto context = own(heif_context_alloc(), heif_context_free);
        heif_context_set_max_decoding_threads(context.get(), 0);
        check(heif_context_read_from_file(context.get(), "input.heic", nullptr));
        heif_image_handle* raw = nullptr;
        check(heif_context_get_primary_image_handle(context.get(), &raw));
        auto base = own(raw, heif_image_handle_release);
        require(heif_image_handle_has_alpha_channel(raw) &&
                bool(heif_image_handle_is_premultiplied_alpha(raw)) == prem &&
                heif_image_handle_get_number_of_auxiliary_images(raw, 0) == 2,
                "unexpected alpha association or auxiliary count");
        heif_item_id id;
        require(heif_image_handle_get_list_of_auxiliary_image_IDs(
                    raw, LIBHEIF_AUX_IMAGE_FILTER_OMIT_ALPHA, &id, 1) == 1, "missing gain map");
        check(heif_image_handle_get_auxiliary_image_handle(raw, id, &raw));
        auto map = own(raw, heif_image_handle_release);
        const char* type = nullptr;
        check(heif_image_handle_get_auxiliary_type(raw, &type));
        const bool apple = type && !std::strcmp(type, "urn:com:apple:photo:2020:aux:hdrgainmap");
        heif_image_handle_release_auxiliary_type(raw, &type);
        require(apple && heif_image_handle_get_list_of_metadata_block_IDs(raw, "mime", &id, 1) == 1,
                "missing Apple gain map or XMP");
        std::string xmp(heif_image_handle_get_metadata_size(raw, id), 0);
        check(heif_image_handle_get_metadata(raw, id, xmp.data()));
        require(xmp.find("HDRGainMapHeadroom>4<") != std::string::npos, "unexpected headroom");

        auto options = own(heif_decoding_options_alloc(), heif_decoding_options_free);
        options->strict_decoding = 1;
        options->num_codec_threads = 1;
        options->decoder_id = "libde265";
        auto dump = [&](const char* name, heif_chroma chroma, heif_channel channel, int depth) {
            const bool gain = channel == heif_channel_Y;
            const bool packed = channel == heif_channel_interleaved;
            options->output_image_nclx_profile_passthrough = !packed;
            heif_image* img = nullptr;
            check(heif_decode_image(gain ? map.get() : base.get(), &img,
                                    packed ? heif_colorspace_RGB : heif_colorspace_undefined,
                                    chroma, options.get()));
            auto guard = own(img, heif_image_release);
            const int width = gain ? w / 2 : w, height = gain ? h / 2 : h;
            require((gain || bool(heif_image_is_premultiplied_alpha(img)) == prem) &&
                    heif_image_get_width(img, channel) == width &&
                    heif_image_get_height(img, channel) == height &&
                    heif_image_get_bits_per_pixel_range(img, channel) == depth,
                    "incorrect plane geometry, depth or association");
            size_t stride;
            auto* p = heif_image_get_plane_readonly2(img, channel, &stride);
            const size_t row = size_t(width) * (depth > 8 ? 2 : 1) * (packed ? 4 : 1);
            require(p && stride >= row, "invalid plane or stride");
            std::ofstream out(name, std::ios::binary);
            out.exceptions(std::ios::failbit | std::ios::badbit);
            for (int y = 0; y < height; ++y)
                out.write(reinterpret_cast<const char*>(p + y * stride), row);
            out.close();
        };
        dump("gain.ref", heif_chroma_undefined, heif_channel_Y, 8);
        dump("alpha.ref", heif_chroma_undefined, heif_channel_Alpha, bits);
        dump("rgba8.ref", heif_chroma_interleaved_RGBA, heif_channel_interleaved, 8);
        dump("rgba10.ref", heif_chroma_interleaved_RRGGBBAA_LE, heif_channel_interleaved, 10);
    }
    heif_deinit();
    return 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
