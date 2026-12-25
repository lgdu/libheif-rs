// SPDX-License-Identifier: LGPL-3.0-or-later
// Public API only. Inputs are small fixtures created by tracks.py.
#include <algorithm>
static void write_tracks(heif_context* ctx, bool av1, const char* path, int bits, int layout) {
    heif_context_set_sequence_timescale(ctx, scale);
    auto config = own(heif_track_options_alloc(), heif_track_options_release);
    heif_track_options_set_timescale(config.get(), scale);
    std::vector<decltype(get_encoder(ctx,av1,-1))> encoders;
    auto add = [&](heif_track_type kind) {
        encoders.push_back(get_encoder(ctx, av1, -1));
        auto& enc = encoders.back();
        auto opts = own(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
        opts->gop_structure = heif_sequence_gop_structure_lowdelay;
        opts->keyframe_distance_max = 3;
        opts->save_alpha_channel = 0;
        heif_track* t = nullptr;
        check(heif_context_add_visual_sequence_track(ctx, size, size, kind, config.get(), opts.get(), &t));
        auto track = own(t, heif_track_release);
        for (int i=0; i<6; ++i) {
            uint32_t dt;
            std::cin.read(reinterpret_cast<char*>(&dt), sizeof(dt));
            heif_image* img = nullptr;
            check(heif_image_create(size, size, heif_colorspace_YCbCr, heif_chroma_420, &img));
            auto frame = own(img, heif_image_release);
            planes(img, bits, false, true, size, size);
            heif_image_set_duration(img, dt);
            check(heif_track_encode_sequence_image(t, img, enc.get(), opts.get()));
        }
        check(heif_track_encode_end_of_sequence(t, enc.get()));
        return track;
    };
    auto first = add(layout & 1 ? heif_track_type_video : heif_track_type_image_sequence);
    auto second = layout & 2 ? add(layout & 1 ? heif_track_type_image_sequence : heif_track_type_video)
                              : decltype(first)(nullptr, heif_track_release);
    heif_track_options_set_timescale(config.get(), 2000);
    heif_track* raw = nullptr;
    check(heif_context_add_uri_metadata_sequence_track(ctx, "urn:example:heif:telemetry", config.get(), &raw));
    auto meta = own(raw, heif_track_release);
    heif_track_add_reference_to_track(raw, heif_track_reference_type_description, first.get());
    if (second) heif_track_add_reference_to_track(raw, heif_track_reference_type_description, second.get());
    heif_track_add_reference_to_track(first.get(), heif_fourcc('x','r','e','f'), raw);
    for (int i=0; i<3; ++i) {
        uint32_t dt;
        std::cin.read(reinterpret_cast<char*>(&dt), sizeof(dt));
        std::vector<uint8_t> bytes(3+i);
        std::cin.read(reinterpret_cast<char*>(bytes.data()), bytes.size());
        auto sample = own(heif_raw_sequence_sample_alloc(), heif_raw_sequence_sample_release);
        heif_raw_sequence_sample_set_duration(sample.get(), dt);
        check(heif_raw_sequence_sample_set_data(sample.get(),bytes.data(),bytes.size()));
        check(heif_track_add_raw_sequence_sample(raw,sample.get()));
    }
    check(heif_context_write_to_file(ctx,path));
}

static void read_tracks(heif_context* ctx, const char* path, int one_pass = 0) {
    check(heif_context_read_from_file(ctx,path,nullptr));
    auto first = own(heif_context_get_track(ctx,0),heif_track_release);
    std::vector<uint32_t> ids(heif_context_number_of_sequence_tracks(ctx));
    heif_context_get_track_ids(ctx,ids.data());
    std::cout << heif_context_get_sequence_timescale(ctx) << ' ' << heif_context_get_sequence_duration(ctx)
              << ' ' << heif_track_get_id(first.get()) << ' ' << ids.size() << '\n';
    for (auto id:ids) {
        auto t=own(heif_context_get_track(ctx,id),heif_track_release);
        auto entry=heif_track_get_sample_entry_type_of_first_cluster(t.get());
        std::cout << "t " << id << ' ' << heif_track_get_track_handler_type(t.get())
                  << ' ' << heif_track_get_timescale(t.get()) << ' ' << entry;
        if (entry == heif_fourcc('u','r','i','m')) {
            const char* uri=nullptr;
            check(heif_track_get_urim_sample_entry_uri_of_first_cluster(t.get(),&uri));
            std::cout << ' ' << uri;
            heif_string_release(uri);
        }
        std::cout << '\n';
        std::vector<uint32_t> types(heif_track_get_number_of_track_reference_types(t.get()));
        if (!types.empty()) heif_track_get_track_reference_types(t.get(),types.data());
        for (auto kind:types) {
            std::vector<uint32_t> to(heif_track_get_number_of_track_reference_of_type(t.get(),kind));
            if (to.empty() || heif_track_get_references_from_track(t.get(),kind,to.data())!=to.size())
                throw std::runtime_error("reference count");
            for (auto dest:to) {
                auto other=own(heif_context_get_track(ctx,dest),heif_track_release);
                std::vector<uint32_t> from(ids.size());
                auto n=heif_track_find_referring_tracks(other.get(),kind,from.data(),from.size());
                if (n>from.size() || std::find(from.begin(),from.begin()+n,id)==from.begin()+n)
                    throw std::runtime_error("reverse reference");
                std::cout << "r " << id << ' ' << kind << ' ' << dest << '\n';
            }
        }
        // Public looping AVIF files can repeat forever. For these fixtures
        // the driver supplies the physical stsz count per visible track.
        for (int i=0;;++i) {
            if (one_pass && i==one_pass) break;
            if (i>100) throw std::runtime_error("unexpected raw sample count");
            heif_raw_sequence_sample* raw=nullptr;
            auto e=heif_track_get_next_raw_sequence_sample(t.get(),&raw);
            if (e.code==heif_error_End_of_sequence) {
                if (one_pass) throw std::runtime_error("short raw sample pass");
                break;
            }
            check(e);
            auto sample=own(raw,heif_raw_sequence_sample_release);
            size_t len=0;
            auto* data=heif_raw_sequence_sample_get_data(raw,&len);
            if (heif_raw_sequence_sample_get_data_size(raw)!=len) throw std::runtime_error("size");
            std::cout << "s " << id << ' ' << heif_raw_sequence_sample_get_duration(raw) << ' ' << len << '\n';
            std::cout.write(reinterpret_cast<const char*>(data),len);
        }
    }
}
