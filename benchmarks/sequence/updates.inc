// SPDX-License-Identifier: LGPL-3.0-or-later
#include <libheif/heif_items.h>
#include <libheif/heif_metadata.h>

static void update_text(heif_context* ctx, bool av1, const char* path, const std::string& code) {
    auto encoder = get_encoder(ctx, av1, -1);
    heif_image* img = nullptr;
    check(heif_image_create(size, size, heif_colorspace_YCbCr, heif_chroma_420, &img));
    auto im = own(img, heif_image_release);
    planes(img, 8, false, true, size, size);
    heif_image_handle* h = nullptr;
    check(heif_context_encode_image(ctx, img, encoder.get(), nullptr, &h));
    auto handle = own(h, heif_image_handle_release);
    std::string caption((std::istreambuf_iterator<char>(std::cin)), {});
    auto method = code == "deflate"         ? heif_metadata_compression_deflate
                  : code == "compress_zlib" ? heif_metadata_compression_zlib
                  : code == "br"            ? heif_metadata_compression_brotli
                                            : heif_metadata_compression_off;
    heif_item_id id;
    check(heif_context_add_mime_item(ctx, "text/plain", method, caption.data(), int(caption.size()), &id));
    check(heif_context_add_item_reference(ctx, heif_fourcc('t', 'e', 'x', 't'), id,
                                          heif_image_handle_get_item_id(h)));
    check(heif_item_set_property_extended_language(ctx, id, "zh-Hans", nullptr));
    check(heif_context_write_to_file(ctx, path));
}

static void update_read(heif_context* ctx, const char* path, const std::string& code) {
    auto status = heif_context_read_from_file(ctx, path, nullptr);
    if (code == "inline" && status.code == heif_error_Invalid_input &&
        status.subcode == heif_suberror_Invalid_region_data) {
        std::cout << "unsupported deflate";
        return;
    }
    check(status);
    if (code == "public") {
        auto t = own(heif_context_get_track(ctx, 0), heif_track_release);
        heif_raw_sequence_sample* s = nullptr;
        check(heif_track_get_next_raw_sequence_sample(t.get(), &s));
        auto sample = own(s, heif_raw_sequence_sample_release);
        std::cout << heif_track_get_id(t.get()) << ' '
                  << annotation_string(heif_track_get_gimi_track_content_id(t.get())) << ' '
                  << annotation_string(heif_raw_sequence_sample_get_gimi_sample_content_id(s));
        return;
    }
    heif_image_handle* h = nullptr;
    check(heif_context_get_primary_image_handle(ctx, &h));
    auto handle = own(h, heif_image_handle_release);
    heif_item_id id = 0;
    if (code != "mask" && code != "inline") {
        if (heif_image_handle_get_list_of_text_item_ids(h, &id, 1) != 1)
            throw std::runtime_error("text link");
        heif_text_item* item = nullptr;
        check(heif_context_get_text_item(ctx, id, &item));
        auto text = own(item, heif_text_item_release);
        char* lang = nullptr;
        check(heif_text_item_get_property_extended_language(item, &lang));
        if (annotation_string(lang) != "zh-Hans")
            throw std::runtime_error("caption language");
        const char* content = heif_text_item_get_content(item);
        if (!content) {
            size_t n = 0;
            auto err = heif_item_get_item_data(ctx, id, nullptr, nullptr, &n);
            if (err.subcode != heif_suberror_Unsupported_header_compression_method)
                throw std::runtime_error("caption");
            std::cout << "unsupported encoding";
        } else
            std::cout << annotation_string(content);
        return;
    }
    if (heif_image_handle_get_list_of_region_item_ids(h, &id, 1) != 1)
        throw std::runtime_error("region link");
    heif_region_item* a = nullptr;
    check(heif_context_get_region_item(ctx, id, &a));
    auto item = own(a, heif_region_item_release);
    if (code == "inline" && heif_region_item_get_number_of_regions(a) == 0) {
        std::cout << "empty region";
        return;
    }
    heif_region* r = nullptr;
    if (heif_region_item_get_list_of_regions(a, &r, 1) != 1)
        throw std::runtime_error("mask");
    auto region = own(r, heif_region_release);
    int32_t x = 0, y = 0;
    uint32_t w = 0, height = 0;
    heif_image* im = nullptr;
    auto err = heif_region_get_mask_image(r, &x, &y, &w, &height, &im);
    if (err.subcode == heif_suberror_Unsupported_color_conversion) {
        heif_item_id ref = 0;
        check(heif_region_get_referenced_mask_ID(r, &x, &y, &w, &height, &ref));
        heif_image_handle* mh = nullptr;
        check(heif_context_get_image_handle(ctx, ref, &mh));
        auto source = own(mh, heif_image_handle_release);
        check(heif_decode_image(mh, &im, heif_colorspace_undefined, heif_chroma_undefined, nullptr));
        auto pic = own(im, heif_image_release);
        size_t stride = 0;
        auto g = heif_image_get_plane_readonly2(im, heif_channel_G, &stride);
        if (!g)
            throw std::runtime_error("overlay RGB");
        int width = heif_image_get_width(im, heif_channel_G), hgt = heif_image_get_height(im, heif_channel_G);
        int bits = heif_image_get_bits_per_pixel_range(im, heif_channel_G);
        std::cout << "rgb " << width << " " << hgt << " " << bits << "\n";
        for (auto c : {heif_channel_G, heif_channel_B, heif_channel_R}) {
            auto p = heif_image_get_plane_readonly2(im, c, &stride);
            if (!p)
                throw std::runtime_error("overlay plane");
            for (int j = 0; j < hgt; j++)
                std::cout.write(reinterpret_cast<const char*>(p + j * stride), width * ((bits + 7) / 8));
        }
        return;
    }
    check(err);
    auto mask = own(im, heif_image_release);
    if (x != 1 || y != -2)
        throw std::runtime_error("mask origin");
    region_plane(im, true);
}
