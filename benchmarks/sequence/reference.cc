// SPDX-License-Identifier: LGPL-3.0-or-later
// Both directions use only the public libheif sequence API.
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>
#include <libheif/heif_tiling.h>
#include <vector>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>

static void check(heif_error err) {
    if (err.code != heif_error_Ok) throw std::runtime_error(err.message);
}

template<class T, class Free> static auto own(T* p, Free release) {
    if (!p) throw std::runtime_error("missing libheif object");
    return std::unique_ptr<T, Free>(p, release);
}

constexpr int size = 64, scale = 1000;
static void planes(heif_image* image, int depth, bool alpha, bool writing, int w, int h, bool full = false) {
    for (auto c : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha}) {
        if (c == heif_channel_Alpha && !alpha) continue;
        bool chroma = !full && (c == heif_channel_Cb || c == heif_channel_Cr);
        int width = chroma ? (w+1)/2 : w;
        int height = chroma ? (h+1)/2 : h;
        size_t stride = 0, len = width * (depth == 8 ? 1 : 2);
        if (writing) check(heif_image_add_plane(image, c, width, height, depth));
        auto* data = heif_image_get_plane2(image, c, &stride);
        if (!data || stride < len || heif_image_get_width(image, c) != width ||
            heif_image_get_height(image, c) != height || heif_image_get_bits_per_pixel_range(image, c) != depth)
            throw std::runtime_error("unexpected plane layout");
        for (int y = 0; y < height; ++y) {
            auto row = reinterpret_cast<char*>(data + y * stride);
            if (writing) std::cin.read(row, len);
            else std::cout.write(row, len);
        }
    }
}

static auto get_encoder(heif_context* ctx, bool av1, int quality) {
    heif_encoder* enc = nullptr;
    const heif_encoder_descriptor* desc[16];
    int n = heif_get_encoder_descriptors(av1 ? heif_compression_AV1 : heif_compression_HEVC,
                                         nullptr, desc, 16);
    for (int i = 0; i < n; ++i) {
        if (std::string(heif_encoder_descriptor_get_id_name(desc[i])) == (av1 ? "aom" : "x265")) {
            check(heif_context_get_encoder(ctx, desc[i], &enc));
            break;
        }
    }
    auto encoder = own(enc, heif_encoder_release);
    if (quality < 0) check(heif_encoder_set_lossless(enc, 1));
    else check(heif_encoder_set_lossy_quality(enc, quality));
    check(heif_encoder_set_parameter_string(enc, "chroma", "420"));
    return encoder;
}

static void encode(heif_context* ctx, bool av1, const char* path, int depth, bool alpha,
                   int interval, int plays, int quality, int b, int cover, bool open, bool pyramid, bool prem = false, bool small_ctu = false) {
    if (cover) {
        auto still = get_encoder(ctx, av1, -1);
        heif_image* img = nullptr;
        check(heif_image_create(128, 64, heif_colorspace_YCbCr, heif_chroma_420, &img));
        auto frame = own(img, heif_image_release);
        planes(img, cover, false, true, 128, 64);
        heif_image_handle* handle = nullptr;
        check(heif_context_encode_image(ctx, img, still.get(), nullptr, &handle));
        auto primary = own(handle, heif_image_handle_release);
        check(heif_context_set_primary_image(ctx, handle));
    }
    heif_context_set_sequence_timescale(ctx, scale);
    heif_context_set_number_of_sequence_repetitions(ctx, plays);
    auto encoder = get_encoder(ctx, av1, quality);
    auto* enc = encoder.get();
    if (small_ctu) check(heif_encoder_set_parameter_string(enc, "x265:ctu", "32"));
    auto opts = own(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
    opts->gop_structure = interval == 1 ? heif_sequence_gop_structure_intra_only
                                        : heif_sequence_gop_structure_lowdelay;
    if (b) {
        if (av1) throw std::runtime_error("HEVC required");
        opts->gop_structure = heif_sequence_gop_structure_unrestricted;
        check(heif_encoder_set_parameter_string(enc, "x265:bframes", std::to_string(b).c_str()));
        check(heif_encoder_set_parameter_string(enc, "x265:b-adapt", "0"));
        check(heif_encoder_set_parameter_string(enc, "x265:b-pyramid", pyramid ? "1" : "0"));
        if (depth == 8 && quality < 0)
            check(heif_encoder_set_parameter_string(enc, "x265:ctu", "32"));
        check(heif_encoder_set_parameter_string(enc, "x265:open-gop", open ? "1" : "0"));
        check(heif_encoder_set_parameter_string(enc, "x265:scenecut", "0"));
    }
    opts->keyframe_distance_max = interval;
    opts->save_alpha_channel = alpha;
    auto config = own(heif_track_options_alloc(), heif_track_options_release);
    heif_track_options_set_timescale(config.get(), scale);
    heif_track* t = nullptr;
    check(heif_context_add_visual_sequence_track(ctx, size, size, heif_track_type_image_sequence,
                                                config.get(), opts.get(), &t));
    auto track = own(t, heif_track_release);
    while (std::cin.peek() != EOF) {
        uint32_t dt;
        std::cin.read(reinterpret_cast<char*>(&dt), sizeof(dt));
        heif_image* img = nullptr;
        check(heif_image_create(size, size, heif_colorspace_YCbCr, heif_chroma_420, &img));
        auto frame = own(img, heif_image_release);
        planes(img, depth, alpha, true, size, size);
        heif_image_set_duration(img, dt);
        if (prem) heif_image_set_premultiplied_alpha(img, 1);
        check(heif_track_encode_sequence_image(t, img, enc, opts.get()));
    }
    if (prem) {
        if (heif_context_number_of_sequence_tracks(ctx) != 2)
            throw std::runtime_error("missing automatic alpha track");
        uint32_t ids[2];
        heif_context_get_track_ids(ctx, ids);
        auto a = own(heif_context_get_track(ctx, ids[ids[0] == heif_track_get_id(t)]), heif_track_release);
        heif_track_add_reference_to_track(t, heif_fourcc('p','r','e','m'), a.get());
    }
    check(heif_track_encode_end_of_sequence(t, enc));
    check(heif_context_write_to_file(ctx, path));
}

static void read_cover(heif_context* ctx, bool av1, const char* path, int depth) {
    check(heif_context_read_from_file(ctx, path, nullptr));
    if (!heif_context_has_sequence(ctx) || heif_context_get_number_of_top_level_images(ctx) != 1)
        throw std::runtime_error("expected one primary still and a sequence");
    heif_image_handle* handle = nullptr;
    check(heif_context_get_primary_image_handle(ctx, &handle));
    auto primary = own(handle, heif_image_handle_release);
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->strict_decoding = 1;
    opts->decoder_id = av1 ? "dav1d" : "libde265";
    opts->output_image_nclx_profile_passthrough = 1;
    heif_image* img = nullptr;
    check(heif_decode_image(handle, &img, heif_colorspace_undefined, heif_chroma_undefined, opts.get()));
    auto frame = own(img, heif_image_release);
    planes(img, depth, false, false, 128, 64);
}

static void decode(heif_context* ctx, bool av1, const char* path, int depth, bool alpha, int threads, int replay, int selected = -1, bool dynamic = false, bool mono = false) {
    check(heif_context_read_from_file(ctx, path, nullptr));
    auto t = own(heif_context_get_track(ctx, selected < 0 ? 0 : selected), heif_track_release);
    if (selected < 0 && (!heif_context_has_sequence(ctx) || heif_context_number_of_sequence_tracks(ctx) != 1 + alpha ||
        heif_track_get_track_handler_type(t.get()) != heif_track_type_image_sequence ||
        bool(heif_track_has_alpha_channel(t.get())) != alpha))
        throw std::runtime_error("unexpected track layout");
    uint16_t w, h;
    check(heif_track_get_image_resolution(t.get(), &w, &h));
    std::cout << w << ' ' << h << ' ' << heif_context_get_sequence_timescale(ctx) << ' ' << heif_track_get_timescale(t.get())
              << ' ' << heif_track_get_number_of_repetitions(t.get()) << '\n';
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    if (!dynamic) opts->decoder_id = av1 ? "dav1d" : "libde265";
    opts->strict_decoding = 1;
    opts->ignore_sequence_editlist = !replay;
    opts->num_codec_threads = threads;
    opts->output_image_nclx_profile_passthrough = 1;
    const bool unbounded = heif_track_get_number_of_repetitions(t.get()) ==
                           heif_sequence_track_number_of_repetitions_infinite;
    for (int i = 0; i < 100; ++i) {
        if (replay && unbounded && i == replay) return;
        heif_image* img = nullptr;
        auto err = heif_track_decode_next_image(t.get(), &img, heif_colorspace_undefined,
                                                heif_chroma_undefined, opts.get());
        if (err.code == heif_error_End_of_sequence) return;
        check(err);
        auto frame = own(img, heif_image_release);
        uint32_t dt = heif_image_get_duration(img);
        std::cout.write(reinterpret_cast<char*>(&dt), sizeof(dt));
        // Timeline comparisons can switch bit depth at a chunk boundary.
        int bits = depth ? depth : heif_image_get_bits_per_pixel_range(img, heif_channel_Y);
        if (!depth) std::cout.put(static_cast<char>(bits));
        if (dynamic) {
            w = heif_image_get_width(img,heif_channel_Y);
            h = heif_image_get_height(img,heif_channel_Y);
            std::cout.write(reinterpret_cast<char*>(&w),sizeof(w));
            std::cout.write(reinterpret_cast<char*>(&h),sizeof(h));
        }
        if (alpha && !heif_image_has_channel(img, heif_channel_Alpha))
            throw std::runtime_error("missing decoded Alpha");
        if (mono) {
            size_t stride = 0;
            auto y = heif_image_get_plane_readonly2(img, heif_channel_Y, &stride);
            const size_t len = w * (bits == 8 ? 1 : 2);
            if (!y || stride < len || heif_image_get_width(img, heif_channel_Y) != w ||
                heif_image_get_height(img, heif_channel_Y) != h ||
                heif_image_get_bits_per_pixel_range(img, heif_channel_Y) != bits)
                throw std::runtime_error("unexpected auxiliary layout");
            for (int row = 0; row < h; ++row)
                std::cout.write(reinterpret_cast<const char*>(y + row * stride), len);
        } else {
            planes(img, bits, alpha, false, w, h);
        }
    }
    throw std::runtime_error("extra frames");
}

// Match the native and interleaved RGB checks in sequence_vfr_durations.cc.
static void frame_times(heif_context* ctx, const char* path, bool rgb) {
    check(heif_context_read_from_file(ctx, path, nullptr));
    auto t = own(heif_context_get_track(ctx, 0), heif_track_release);
    if (!t) throw std::runtime_error("missing visual track");
    std::cout << heif_track_get_timescale(t.get());
    for (int i = 0; i < 100; ++i) {
        heif_image* img = nullptr;
        auto err = heif_track_decode_next_image(t.get(), &img,
              rgb ? heif_colorspace_RGB : heif_colorspace_undefined,
              rgb ? heif_chroma_interleaved_RGB : heif_chroma_undefined, nullptr);
        if (err.code == heif_error_End_of_sequence) return;
        check(err);
        auto frame = own(img, heif_image_release);
        if (!heif_image_has_channel(img, rgb ? heif_channel_interleaved : heif_channel_Y))
            throw std::runtime_error("unexpected frame layout");
        std::cout << ' ' << heif_image_get_duration(img);
    }
    throw std::runtime_error("frame limit");
}

#include "auxiliary.inc"
#include "tracks.inc"
#include "album.inc"
#include "regions.inc"
#include "camera.inc"
#include "annotations.inc"
#include "updates.inc"
#include "profile.inc"

int main(int argc, char** argv) try {
    if (argc != 5 && argc != 7 && argc != 8 && argc != 9 && argc != 11 && argc != 13)
        throw std::runtime_error("expected read/write arguments");
    check(heif_init(nullptr));
    std::cin.exceptions(std::ios::badbit | std::ios::failbit);
    std::cout.exceptions(std::ios::badbit | std::ios::failbit);
    {
        auto ctx = own(heif_context_alloc(), heif_context_free);
        bool av1 = std::string(argv[2]) == "avif";
        int depth = std::stoi(argv[4]);
        bool alpha = argc > 5 && std::stoi(argv[5]);
        if(argc==7 && std::string(argv[1])=="profile-copy")
            profile_copy(depth,argv[6]);
        else if(argc==7 && std::string(argv[1])=="profile-write")
            profile_write(ctx.get(),av1,argv[3],depth,alpha,argv[6]);
        else if(argc==7 && std::string(argv[1])=="profile-read")
            profile_read(ctx.get(),av1,argv[3],depth,alpha);
        else if(argc==7 && std::string(argv[1])=="update-packets")
            read_tracks(ctx.get(),argv[3],std::stoi(argv[5]));
        else if(argc==7 && std::string(argv[1])=="update-read")
            update_read(ctx.get(),argv[3],argv[6]);
        else if(argc==7 && std::string(argv[1])=="update-text")
            update_text(ctx.get(),av1,argv[3],argv[6]);
        else if (argc == 7 && std::string(argv[1]) == "camera-write")
            camera_write(ctx.get(),av1,argv[3],std::stoi(argv[5]));
        else if (argc == 7 && std::string(argv[1]) == "camera-read")
            camera_read(ctx.get(),argv[3]);
        else if (argc == 7 && std::string(argv[1]) == "annotations-write")
            write_annotations(ctx.get(),av1,argv[3],std::stoi(argv[5]),argv[6]);
        else if (argc == 7 && std::string(argv[1]) == "annotations-read")
            read_annotations(ctx.get(),argv[3]);
        else if (argc == 7 && std::string(argv[1]) == "regions-write")
            write_regions(ctx.get(),av1,argv[3],std::stoi(argv[5]));
        else if (argc == 7 && std::string(argv[1]) == "regions-read")
            read_regions(ctx.get(),argv[3]);
        else if (argc == 5 && std::string(argv[1]) == "frame-times")
            frame_times(ctx.get(), argv[3], depth != 0);
        else if (argc == 5 && std::string(argv[1]) == "public-depth")
            public_depth(ctx.get(),av1,argv[3]);
        else if (argc == 9 && std::string(argv[1]) == "album-write")
            album_write(ctx.get(),av1,argv[3],depth,std::stoi(argv[5]));
        else if (argc == 9 && std::string(argv[1]) == "album-read")
            album_read(ctx.get(),av1,argv,depth);
        else if (argc == 7 && std::string(argv[1]) == "dynamic")
            decode(ctx.get(),av1,argv[3],0,false,std::stoi(argv[6]),std::stoi(argv[5]),0,true);
        else if (argc == 7 && std::string(argv[1]) == "tracks-write")
            write_tracks(ctx.get(),av1,argv[3],depth,std::stoi(argv[5]));
        else if (argc == 5 && std::string(argv[1]) == "tracks-read")
            read_tracks(ctx.get(),argv[3]);
        else if (argc == 8 && std::string(argv[1]) == "player-mono")
            decode(ctx.get(), av1, argv[3], depth, false, 1, std::stoi(argv[7]), std::stoi(argv[6]), false, true);
        else if (argc == 8 && std::string(argv[1]) == "player-read")
            decode(ctx.get(), av1, argv[3], depth, alpha, 1, std::stoi(argv[7]), std::stoi(argv[6]));
        else if (argc == 7 && std::string(argv[1]) == "tracks-decode")
            decode(ctx.get(),av1,argv[3],depth,false,std::stoi(argv[6]),0,std::stoi(argv[5]));
        else if (argc == 9 && (std::string(argv[1]) == "aux-read" || std::string(argv[1]) == "aux-write" || std::string(argv[1]) == "aux-ctu"))
            auxiliary(ctx.get(), av1, argv, depth, std::stoi(argv[5]), std::stoi(argv[6]));
        else if (argc == 5 && std::string(argv[1]) == "cover")
            read_cover(ctx.get(), av1, argv[3], depth);
        else if ((argc == 9 || argc == 11 || argc == 13) && std::string(argv[1]) == "write")
            encode(ctx.get(), av1, argv[3], depth, alpha, std::stoi(argv[6]), std::stoi(argv[7]),
                   std::stoi(argv[8]), argc >= 11 ? std::stoi(argv[9]) : 0, argc >= 11 ? std::stoi(argv[10]) : 0,
                   argc == 13 && std::stoi(argv[11]), argc == 13 && std::stoi(argv[12]));
        else if ((argc == 7 || argc == 8) && std::string(argv[1]) == "read")
            decode(ctx.get(), av1, argv[3], depth, alpha, std::stoi(argv[6]), argc == 8 ? std::stoi(argv[7]) : 0);
        else throw std::runtime_error("unknown action");
    }
    heif_deinit();
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
