// SPDX-License-Identifier: LGPL-3.0-or-later
// Compiled into the reference worker. All track access uses the unmodified C API.
static void write_poster(heif_context* ctx, bool av1, int bits, const std::string& kind) {
    auto enc = get_encoder(ctx, av1, -1);
    const bool grid = kind == "grid" || kind == "grid-alpha";
    auto tile = [&]() {
        heif_image* im = nullptr;
        check(heif_image_create(grid ? 64 : 128, 64, heif_colorspace_YCbCr, heif_chroma_420, &im));
        auto frame = own(im, heif_image_release);
        planes(im, bits, kind != "grid" && kind != "iovl", true, grid ? 64 : 128, 64);
        heif_image_set_premultiplied_alpha(im, kind == "prem");
        return frame;
    };
    auto a = tile();
    heif_image_handle* handle = nullptr;
    if (grid) {
        auto b = tile();
        heif_image* tiles[] = {a.get(), b.get()};
        // The 1.23.7 implementation takes columns first.
        check(heif_context_encode_grid(ctx, tiles, 2, 1, enc.get(), nullptr, &handle));
    } else {
        check(heif_context_encode_image(ctx, a.get(), enc.get(), nullptr, &handle));
    }
    auto primary = own(handle, heif_image_handle_release);
    if (kind == "iovl") {
        heif_item_id id = heif_image_handle_get_item_id(handle);
        int32_t xy[] = {16, 0};
        uint16_t bg[] = {0, 0, 0, 65535};
        check(heif_context_add_overlay_image(ctx, 128, 64, 1, &id, xy, bg, &handle));
        primary.reset(handle);
    }
    check(heif_context_set_primary_image(ctx, handle));
}

static void require_link(heif_track* from, uint32_t type, uint32_t expected) {
    uint32_t target = 0;
    if (heif_track_get_number_of_track_reference_of_type(from, type) != (expected ? 1u : 0u) ||
        (expected && (heif_track_get_references_from_track(from, type, &target) != 1 || target != expected)))
        throw std::runtime_error("unexpected track reference");
}

static void auxiliary(heif_context* ctx, bool av1, char** args, int bits, int alpha, bool depth) {
    const std::string kind(args[7]);
    if (std::string(args[1]) != "aux-read") {
        if (depth) {
            heif_track* aux = nullptr;
            const auto err = heif_context_add_visual_sequence_track(ctx, size, size,
                heif_track_type_auxiliary, nullptr, nullptr, &aux);
            if (aux) heif_track_release(aux);
            if (err.code != heif_error_Usage_error || err.subcode != heif_suberror_Invalid_parameter_value)
                throw std::runtime_error("unexpected auxv creation result");
            std::cout << "auxv unsupported\n";
            return;
        }
        write_poster(ctx, av1, bits, kind);
        encode(ctx, av1, args[3], bits, alpha != 0, 4, 1, -1, 0, 0, false, false, alpha == 2,
               std::string(args[1]) == "aux-ctu");
        return;
    }
    check(heif_context_read_from_file(ctx, args[3], nullptr));
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->decoder_id = av1 ? "dav1d" : "libde265";
    opts->strict_decoding = 1;
    opts->num_codec_threads = std::stoi(args[8]);
    opts->output_image_nclx_profile_passthrough = 1;
    heif_image_handle* handle = nullptr;
    check(heif_context_get_primary_image_handle(ctx, &handle));
    auto cover = own(handle, heif_image_handle_release);
    const bool mask = kind != "grid" && kind != "iden" && kind != "iovl";
    const bool associated = kind == "prem" || kind == "grid-prem";
    if (heif_context_get_number_of_top_level_images(ctx) != 1 ||
        bool(heif_image_handle_has_alpha_channel(handle)) != mask ||
        bool(heif_image_handle_is_premultiplied_alpha(handle)) != associated)
        throw std::runtime_error("unexpected cover flags");
    heif_image* poster = nullptr;
    const bool rgb = kind == "iovl";
    check(heif_decode_image(handle, &poster, rgb ? heif_colorspace_RGB : heif_colorspace_undefined,
                            rgb ? heif_chroma_interleaved_RGB : heif_chroma_undefined, opts.get()));
    auto image = own(poster, heif_image_release);
    if (rgb) {
        size_t stride = 0;
        auto data = heif_image_get_plane_readonly2(poster, heif_channel_interleaved, &stride);
        if (!data || stride < 384 || heif_image_get_primary_width(poster) != 128 ||
            heif_image_get_primary_height(poster) != 64) throw std::runtime_error("overlay layout");
        for (int y = 0; y < 64; ++y)
            std::cout.write(reinterpret_cast<const char*>(data + y * stride), 384);
    } else {
        planes(poster, bits, mask, false, 128, 64);
    }
    std::vector<uint32_t> ids(heif_context_number_of_sequence_tracks(ctx));
    if (ids.size() != 1u + bool(alpha) + depth || heif_context_get_sequence_timescale(ctx) != scale)
        throw std::runtime_error("unexpected movie");
    heif_context_get_track_ids(ctx, ids.data());
    auto main = own(heif_context_get_track(ctx, 0), heif_track_release);
    uint32_t aid = 0, zid = 0;
    for (auto id : ids) {
        if (id == heif_track_get_id(main.get())) continue;
        auto t = own(heif_context_get_track(ctx, id), heif_track_release);
        require_link(t.get(), heif_fourcc('a','u','x','l'), heif_track_get_id(main.get()));
        std::unique_ptr<const char[]> urn(heif_track_get_auxiliary_info_type_urn(t.get()));
        if (!urn || heif_track_get_track_handler_type(t.get()) != heif_track_type_auxiliary)
            throw std::runtime_error("untyped auxv");
        if (heif_track_get_auxiliary_info_type(t.get()) == heif_auxiliary_track_info_type_alpha) aid = id;
        else if (std::string(urn.get()) == "urn:mpeg:mpegB:cicp:systems:auxiliary:depth" ||
                 (!av1 && std::string(urn.get()) == "urn:mpeg:hevc:2015:auxid:2")) zid = id;
        else throw std::runtime_error("unexpected auxi URN");
    }
    if (bool(aid) != bool(alpha) || bool(zid) != depth ||
        bool(heif_track_has_alpha_channel(main.get())) != bool(alpha))
        throw std::runtime_error("wrong track roles");
    require_link(main.get(), heif_fourcc('p','r','e','m'), alpha == 2 ? aid : 0);
    std::unique_ptr<heif_track, decltype(&heif_track_release)> z(
        depth ? heif_context_get_track(ctx, zid) : nullptr, heif_track_release);
    if (depth && (!z || heif_track_get_timescale(z.get()) != scale))
        throw std::runtime_error("wrong depth clock");
    for (int i = 0; i <= 9; ++i) {
        auto next = [&](heif_track* t) {
            heif_image* raw = nullptr;
            auto err = heif_track_decode_next_image(t, &raw, heif_colorspace_undefined, heif_chroma_undefined, opts.get());
            if (i < 9) check(err);
            else if (err.code != heif_error_End_of_sequence) throw std::runtime_error("expected end");
            return std::unique_ptr<heif_image, decltype(&heif_image_release)>(raw, heif_image_release);
        };
        auto frame = next(main.get());
        auto map = z ? next(z.get()) : decltype(frame)(nullptr, heif_image_release);
        if (i == 9) break;
        if (!frame || (depth && !map)) throw std::runtime_error("missing frame");
        uint32_t dt = heif_image_get_duration(frame.get());
        std::cerr << "frame-prem=" << heif_image_is_premultiplied_alpha(frame.get()) << '\n';
        std::cout.write(reinterpret_cast<const char*>(&dt), sizeof(dt));
        planes(frame.get(), bits, alpha != 0, false, size, size);
        if (map) {
            size_t stride = 0;
            const auto* data = heif_image_get_plane_readonly2(map.get(), heif_channel_Y, &stride);
            size_t len = size * (bits == 8 ? 1 : 2);
            if (!data || stride < len || heif_image_get_duration(map.get()) != dt ||
                heif_image_get_width(map.get(), heif_channel_Y) != size ||
                heif_image_get_height(map.get(), heif_channel_Y) != size ||
                heif_image_get_bits_per_pixel_range(map.get(), heif_channel_Y) != bits)
                throw std::runtime_error("depth layout or timing");
            for (int y = 0; y < size; ++y)
                std::cout.write(reinterpret_cast<const char*>(data + y * stride), len);
        }
    }
}
