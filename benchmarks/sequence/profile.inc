// SPDX-License-Identifier: LGPL-3.0-or-later
#include <libheif/heif_color.h>

static void profile_copy(int version, const std::string& mode) {
    auto dst = own(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
    auto src = own(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
    if (dst->version != 3)
        throw std::runtime_error("sequence options ABI");
    dst->version = version;
    auto color = own(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
    if (mode != "null") {
        src->version = std::stoi(mode);
        src->output_nclx_profile = color.get();
        auto& c = src->color_conversion_options;
        c.preferred_chroma_downsampling_algorithm = heif_chroma_downsampling_nearest_neighbor;
        c.preferred_chroma_upsampling_algorithm = heif_chroma_upsampling_nearest_neighbor;
        c.only_use_preferred_chroma_algorithm = 1;
        src->gop_structure = heif_sequence_gop_structure_unrestricted;
        src->keyframe_distance_min = 2;
        src->keyframe_distance_max = 7;
        src->save_alpha_channel = 0;
        src->content_kind = heif_sequence_content_kind_video;
    }
    heif_sequence_encoding_options_copy(dst.get(), mode == "null" ? nullptr : src.get());
    auto& c = dst->color_conversion_options;
    std::cout << int(dst->version) << ' ' << (dst->output_nclx_profile == color.get()) << ' '
              << int(c.version) << ' ' << c.preferred_chroma_downsampling_algorithm << ' '
              << c.preferred_chroma_upsampling_algorithm << ' ' << int(c.only_use_preferred_chroma_algorithm)
              << ' ' << dst->gop_structure << ' ' << dst->keyframe_distance_min << ' '
              << dst->keyframe_distance_max << ' ' << dst->save_alpha_channel << ' ' << dst->content_kind
              << '\n';
}

static void profile_write(heif_context* ctx, bool av1, const char* path, int depth, bool alpha,
                          const std::string& mode) {
    auto opts = own(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
    auto color = own(heif_nclx_color_profile_alloc(), heif_nclx_color_profile_free);
    check(heif_nclx_color_profile_set_color_primaries(color.get(), 1));
    check(heif_nclx_color_profile_set_transfer_characteristics(color.get(), 13));
    check(heif_nclx_color_profile_set_matrix_coefficients(color.get(), 6));
    color->full_range_flag = 1;
    auto limited = *color;
    limited.full_range_flag = 0;
    const bool video = mode == "video" || mode == "image-on-video";
    const bool convert = mode == "nearest" || mode == "average";
    if (mode == "v1" || mode == "v2" || mode == "drop") {
        opts->version = mode == "v1" ? 1 : mode == "v2" ? 2 : 3;
        opts->save_alpha_channel = 0;
        opts->content_kind = heif_sequence_content_kind_video;
    }
    if (mode == "image-on-video")
        opts->content_kind = heif_sequence_content_kind_image_sequence;
    if (mode == "intra")
        opts->gop_structure = heif_sequence_gop_structure_intra_only;
    if (mode == "bounded" || mode == "unrestricted") {
        opts->keyframe_distance_min = 2;
        opts->keyframe_distance_max = 4;
        if (mode == "unrestricted")
            opts->gop_structure = heif_sequence_gop_structure_unrestricted;
    }
    if (mode == "limited")
        opts->output_nclx_profile = &limited;
    if (mode == "nearest")
        opts->color_conversion_options.preferred_chroma_downsampling_algorithm =
            heif_chroma_downsampling_nearest_neighbor;
    auto op = mode == "null" ? nullptr : opts.get();
    auto encoder = get_encoder(ctx, av1, -1);
    if (!av1 && depth == 8)
        check(heif_encoder_set_parameter_string(encoder.get(), "x265:ctu", "32"));
    heif_context_set_sequence_timescale(ctx, 90000);
    heif_track* t = nullptr;
    check(heif_context_add_visual_sequence_track(
        ctx, size, size, video ? heif_track_type_video : heif_track_type_image_sequence, nullptr, op, &t));
    auto track = own(t, heif_track_release);
    while (std::cin.peek() != EOF) {
        uint32_t dt;
        std::cin.read(reinterpret_cast<char*>(&dt), 4);
        heif_image* img = nullptr;
        check(heif_image_create(size, size, heif_colorspace_YCbCr,
                                convert ? heif_chroma_444 : heif_chroma_420, &img));
        auto f = own(img, heif_image_release);
        planes(img, depth, alpha, true, size, size, convert);
        check(heif_image_set_nclx_color_profile(img, color.get()));
        heif_image_set_duration(img, dt);
        check(heif_track_encode_sequence_image(t, img, encoder.get(), op));
    }
    check(heif_track_encode_end_of_sequence(t, encoder.get()));
    check(heif_context_write_to_file(ctx, path));
}

static void profile_read(heif_context* ctx, bool av1, const char* path, int depth, bool alpha) {
    check(heif_context_read_from_file(ctx, path, nullptr));
    auto t = own(heif_context_get_track(ctx, 0), heif_track_release);
    std::cout << (heif_track_get_track_handler_type(t.get()) == heif_track_type_video ? "vide" : "pict")
              << ' ' << heif_track_get_timescale(t.get()) << '\n';
    if (bool(heif_track_has_alpha_channel(t.get())) != alpha)
        throw std::runtime_error("Alpha policy");
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->num_codec_threads = 1;
    opts->decoder_id = av1 ? "dav1d" : "libde265";
    opts->ignore_sequence_editlist = true;
    opts->output_image_nclx_profile_passthrough = 1;
    for (int i = 0; i < 100; ++i) {
        heif_image* img = nullptr;
        auto status = heif_track_decode_next_image(t.get(), &img, heif_colorspace_undefined,
                                                   heif_chroma_undefined, opts.get());
        if (status.code == heif_error_End_of_sequence)
            return;
        check(status);
        auto f = own(img, heif_image_release);
        heif_color_profile_nclx* profile = nullptr;
        check(heif_image_get_nclx_color_profile(img, &profile));
        auto c = own(profile, heif_nclx_color_profile_free);
        std::cout << c->color_primaries << ' ' << c->transfer_characteristics << ' ' << c->matrix_coefficients
                  << ' ' << int(c->full_range_flag) << '\n';
        uint32_t dt = heif_image_get_duration(img);
        std::cout.write(reinterpret_cast<char*>(&dt), 4);
        planes(img, depth, alpha, false, size, size);
    }
    throw std::runtime_error("unbounded sequence");
}
