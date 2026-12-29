// SPDX-License-Identifier: LGPL-3.0-or-later
// Read a primary or an animation using only the libheif 1.23.7 public API.
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <libheif/heif_sequences.h>

#include <chrono>
#include <csignal>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <vector>

#ifdef HEIF_MEMORY_CHECKPOINTS
#include <unistd.h>
// This worker is separate from both timing runs. Block so its parent can
// inspect residency without allocating a parser inside the image process.
static void checkpoint(char mark) {
    char answer = 0;
    if (write(STDERR_FILENO, &mark, 1) != 1 || read(STDIN_FILENO, &answer, 1) != 1 ||
        answer != mark)
        throw std::runtime_error("RSS checkpoint failed");
}
#else
#define checkpoint(mark) ((void)0)
#endif

#ifdef HEIF_AVIF_METER
extern "C" void avif_meter_begin();
extern "C" void avif_meter_finish();
#elif defined(HEIF_HEIC_METER)
extern "C" void heic_meter_begin();
extern "C" void heic_meter_finish();
#endif

struct Rejected : std::runtime_error {
    using std::runtime_error::runtime_error;
};

static void check(heif_error e) {
    if (e.code == heif_error_Ok) return;
    if (e.code == heif_error_Input_does_not_exist || e.code == heif_error_Plugin_loading_error ||
        (e.code == heif_error_Memory_allocation_error && e.subcode != heif_suberror_Security_limit_exceeded))
        throw std::runtime_error(e.message);
    throw Rejected(e.message);
}

template<class T, class Free> static auto own(T* p, Free release) {
    if (!p) throw std::runtime_error("missing libheif object");
    return std::unique_ptr<T, Free>(p, release);
}

static void require_decoder(heif_compression_format format, const char* name) {
    const heif_decoder_descriptor* codecs[16];
    int n = heif_get_decoder_descriptors(format, codecs, 16);
    for (int i = 0; i < n; ++i) {
        const char* id = heif_decoder_descriptor_get_id_name(codecs[i]);
        if (id && !std::strcmp(id, name)) return;
    }
    throw std::runtime_error(std::string(name) + " unavailable");
}

// Use separate contexts for the compressed and decoded cursors. The
// raw sample API returns decode deltas. Keep edited playback separate.
static void sequence(heif_context* ctx, int threads, bool packets, bool edited) {
    const auto count = heif_context_number_of_sequence_tracks(ctx);
    if (!heif_context_has_sequence(ctx) || (count < 1 || count > 3))
        throw std::runtime_error("unexpected track count");
    uint32_t ids[3] = {};
    heif_context_get_track_ids(ctx, ids);
    // The multi-track fixtures always assign picture track ID 1.
    // Compare its native YUV and attached Alpha. FFmpeg also checks depth.
    const auto id = count == 1 ? ids[0] : 1u;
    auto t = own(heif_context_get_track(ctx, id), heif_track_release);
    if (heif_track_get_id(t.get()) != id || (bool(heif_track_has_alpha_channel(t.get())) != (count > 1)) ||
        heif_track_get_track_handler_type(t.get()) != heif_track_type_image_sequence ||
        heif_track_get_sample_entry_type_of_first_cluster(t.get()) != heif_fourcc('h','v','c','1'))
        throw std::runtime_error("expected an hvc1 picture track");
    uint16_t w, h;
    check(heif_track_get_image_resolution(t.get(), &w, &h));
    std::cout << id << ' ' << w << ' ' << h << ' ' << heif_context_get_sequence_timescale(ctx)
              << ' ' << heif_context_get_sequence_duration(ctx) << ' '
              << heif_track_get_timescale(t.get()) << '\n';
    require_decoder(heif_compression_HEVC, "libde265");
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->decoder_id = "libde265";
    opts->strict_decoding = 1;
    opts->ignore_sequence_editlist = !edited;
    opts->num_codec_threads = threads;
    opts->output_image_nclx_profile_passthrough = 1;
    // The public API supplies durations in media ticks. Accumulate PTS
    // independently and compare to the timestamps returned by ffprobe.
    uint64_t pts = 0;
    for (int i = 0; i <= 24; ++i) {
        if (packets) {
            heif_raw_sequence_sample* raw = nullptr;
            auto result = heif_track_get_next_raw_sequence_sample(t.get(), &raw);
            if (result.code == heif_error_End_of_sequence) return;
            check(result);
            auto sample = own(raw, heif_raw_sequence_sample_release);
            size_t size = 0;
            const auto* bytes = heif_raw_sequence_sample_get_data(raw, &size);
            if (!bytes || !size || size != heif_raw_sequence_sample_get_data_size(raw))
                throw std::runtime_error("unexpected raw sample");
            std::cout << heif_raw_sequence_sample_get_duration(raw) << ' ' << size << '\n';
            std::cout.write(reinterpret_cast<const char*>(bytes), size);
            continue;
        }
        heif_image* img = nullptr;
        auto result = heif_track_decode_next_image(t.get(), &img, heif_colorspace_undefined,
                                                   heif_chroma_undefined, opts.get());
        if (result.code == heif_error_End_of_sequence) return;
        check(result);
        auto frame = own(img, heif_image_release);
        if (heif_image_get_colorspace(img) != heif_colorspace_YCbCr ||
            heif_image_get_chroma_format(img) != heif_chroma_420)
            throw std::runtime_error("unexpected native format");
        const auto dt = heif_image_get_duration(img);
        std::cout << pts << ' ' << dt << ' ' << w << ' ' << h << " 8 420\n";
        pts += dt;
        for (auto channel : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha}) {
            if (channel == heif_channel_Alpha && count == 1) continue;
            const bool full = channel == heif_channel_Y || channel == heif_channel_Alpha;
            const int width = full ? w : (w+1)/2;
            const int height = full ? h : (h+1)/2;
            size_t stride = 0;
            const auto* src = heif_image_get_plane_readonly2(img, channel, &stride);
            if (!src || stride < size_t(width) || heif_image_get_width(img, channel) != width ||
                heif_image_get_height(img, channel) != height ||
                heif_image_get_bits_per_pixel_range(img, channel) != 8)
                throw std::runtime_error("unexpected HEVC plane");
            for (int y = 0; y < height; ++y)
                std::cout.write(reinterpret_cast<const char*>(src + y * stride), width);
        }
    }
    throw std::runtime_error("extra HEVC frames");
}

static void run(const char* file, int threads, std::string_view mode) {
    const bool avif_benchmark = mode == "time-avif-rgb8" || mode == "check-avif-rgb8";
    const bool timed = mode == "time-rgb8" || mode == "time-avif-rgb8";
    const bool benchmark = timed || avif_benchmark || mode == "check-rgb8";
    heif_chroma chroma;
    const bool animation = mode == "sequence" || mode == "packets" || mode == "edited";
    if (animation || mode == "info") chroma = heif_chroma_undefined;
    else if (mode == "rgb8" || benchmark) chroma = heif_chroma_interleaved_RGB;
    else if (mode == "rgba8") chroma = heif_chroma_interleaved_RGBA;
    else if (mode == "wide") chroma = heif_chroma_interleaved_RRGGBB_LE;
    else if (mode == "wide-alpha") chroma = heif_chroma_interleaved_RRGGBBAA_LE;
    else throw std::runtime_error("unknown output mode");

    if (!std::filesystem::is_regular_file(file)) throw std::runtime_error("expected a regular file");
    // Both benchmark workers start with resident bytes.
    std::vector<char> bytes;
    if (benchmark) {
        std::ifstream input(file, std::ios::binary | std::ios::ate);
        const auto length = input.tellg();
        if (length <= 0) throw std::runtime_error("cannot size input");
        bytes.resize(static_cast<size_t>(length));
        if (!input.seekg(0).read(bytes.data(), length)) throw std::runtime_error("short input");
    }
    using Clock = std::chrono::steady_clock;
    checkpoint('I');
    const auto start = Clock::now();
#ifdef HEIF_AVIF_METER
    avif_meter_begin();
#elif defined(HEIF_HEIC_METER)
    heic_meter_begin();
#endif
    auto ctx = own(heif_context_alloc(), heif_context_free);
    heif_context_set_max_decoding_threads(ctx.get(), threads == 1 ? 0 : threads);
    if (bytes.empty()) check(heif_context_read_from_file(ctx.get(), file, nullptr));
    else check(heif_context_read_from_memory_without_copy(ctx.get(), bytes.data(), bytes.size(), nullptr));
    checkpoint('R');
    if (animation) return sequence(ctx.get(), threads, mode == "packets", mode == "edited");
    heif_image_handle* handle = nullptr;
    check(heif_context_get_primary_image_handle(ctx.get(), &handle));
    auto primary = own(handle, heif_image_handle_release);
    const auto id = heif_image_handle_get_item_id(handle);
    const auto type = heif_item_get_item_type(ctx.get(), id);
    const bool grid = type == heif_item_type_grid;
    // The AV1 negative control is an independent av01 item. Never infer
    // the decoder from the filename or primary brand.
    bool av1 = type == heif_item_type_av01;
    if (avif_benchmark && grid) {
        heif_item_id tile = 0;
        check(heif_image_handle_get_grid_image_tile_id(handle, 0, 0, 0, &tile));
        av1 = heif_item_get_item_type(ctx.get(), tile) == heif_item_type_av01;
    }
    if (avif_benchmark && !av1) throw std::runtime_error("expected AV1 primary or grid");
    const char* decoder = av1 ? "dav1d" : "libde265";
    if (!timed) require_decoder(av1 ? heif_compression_AV1 : heif_compression_HEVC, decoder);
    const int w = heif_image_handle_get_width(handle), h = heif_image_handle_get_height(handle);
    if (mode == "info") {
        std::cout << w << ' ' << h << ' ' << heif_image_handle_get_luma_bits_per_pixel(handle)
                  << ' ' << heif_image_handle_has_alpha_channel(handle) << ' '
                  << heif_context_get_number_of_top_level_images(ctx.get()) << ' ' << grid << '\n';
        return;
    }

    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->decoder_id = decoder;
    opts->strict_decoding = 1;
    opts->num_codec_threads = grid ? 1 : threads;
    heif_image* img = nullptr;
    checkpoint('H');
    check(heif_decode_image(handle, &img, heif_colorspace_RGB, chroma, opts.get()));
    auto decoded = own(img, heif_image_release);
    const auto channel = heif_channel_interleaved;
    size_t stride = 0;
    const auto* plane = heif_image_get_plane_readonly2(img, channel, &stride);
#ifdef HEIF_AVIF_METER
    avif_meter_finish();
#elif defined(HEIF_HEIC_METER)
    heic_meter_finish();
#endif
    const auto elapsed = Clock::now() - start;
    checkpoint('P');
    const bool wide = mode == "wide" || mode == "wide-alpha";
    const int channels = (mode == "rgba8" || mode == "wide-alpha") ? 4 : 3;
    const size_t row = size_t(w) * channels * (wide ? 2 : 1);
    if (!plane || w <= 0 || h <= 0 || stride < row || heif_image_get_chroma_format(img) != chroma ||
        heif_image_get_width(img, channel) != w || heif_image_get_height(img, channel) != h)
        throw std::runtime_error("unexpected decoded plane layout");
    if (timed) {
        if (av1 != avif_benchmark || heif_image_get_bits_per_pixel_range(img, channel) != 8)
            throw std::runtime_error("unexpected timed RGB8 format");
        std::cout << w << ' ' << h << ' ' << row * h << ' '
                  << std::chrono::duration_cast<std::chrono::nanoseconds>(elapsed).count() << '\n';
        return;
    }
    std::cout << w << ' ' << h << ' ' << heif_image_get_bits_per_pixel_range(img, channel) << '\n';
    for (int y = 0; y < h; ++y)
        std::cout.write(reinterpret_cast<const char*>(plane + y * stride), row);
}

int main(int argc, char** argv) try {
    checkpoint('E');
    if (argc != 4 || (std::strcmp(argv[2], "1") && std::strcmp(argv[2], "2") && std::strcmp(argv[2], "4")))
        throw std::runtime_error("expected file, threads (1, 2 or 4), mode");
    if (std::strcmp(heif_get_version(), "1.23.7") || heif_get_version_number() != LIBHEIF_NUMERIC_VERSION)
        throw std::runtime_error("expected libheif 1.23.7");
    if (heif_init(nullptr).code != heif_error_Ok)
        throw std::runtime_error("cannot initialize libheif");
    struct Cleanup { ~Cleanup() { heif_deinit(); } } cleanup;
    checkpoint('L');
#ifdef SIGPIPE
    std::signal(SIGPIPE, SIG_IGN);
#endif
    run(argv[1], argv[2][0] - '0', argv[3]);
    if (!std::cout.flush()) throw std::runtime_error("cannot write output");
    return 0;
} catch (const Rejected& e) {
    std::cerr << e.what() << '\n';
    return 1;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 2;
}
