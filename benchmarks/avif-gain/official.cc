// SPDX-License-Identifier: LGPL-3.0-or-later
// Read AVIF primaries, independent items and tracks through the libheif public API.
#include <libheif/heif.h>
#include <libheif/heif_sequences.h>
#include <cinttypes>
#include <charconv>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

namespace {
using Error = std::runtime_error;

void check(heif_error result) {
    if (result.code != heif_error_Ok)
        throw Error(result.message ? result.message : "libheif error");
}

template<class T, class F>
auto own(T* ptr, F release) {
    if (!ptr) throw Error("missing libheif object");
    return std::unique_ptr<T, F>(ptr, release);
}

struct Library {
    Library() {
        if (std::strcmp(heif_get_version(), "1.23.7") ||
            heif_get_version_number() != LIBHEIF_NUMERIC_VERSION)
            throw Error("expected libheif 1.23.7");
        check(heif_init(nullptr));
    }
    ~Library() { heif_deinit(); }
};

void require_dav1d() {
    // libheif may otherwise fall back when a requested plugin is absent.
    const heif_decoder_descriptor* codecs[16];
    int count = heif_get_decoder_descriptors(heif_compression_AV1, codecs, 16);
    for (int i = 0; i < count; ++i) {
        const char* id = heif_decoder_descriptor_get_id_name(codecs[i]);
        if (id && !std::strcmp(id, "dav1d")) return;
    }
    throw Error("missing dav1d decoder");
}

void plane(const heif_image* im, heif_channel ch, int w, int h, int bits) {
    size_t stride = 0;
    const auto* bytes = heif_image_get_plane_readonly2(im, ch, &stride);
    const size_t length = size_t(w) * (bits == 8 ? 1 : 2);
    if (!bytes || stride < length || heif_image_get_width(im, ch) != w ||
        heif_image_get_height(im, ch) != h || (bits != 8 && bits != 10 && bits != 12) ||
        heif_image_get_bits_per_pixel_range(im, ch) != bits) throw Error("unexpected plane");
    for (int y = 0; y < h; ++y)
        if (std::fwrite(bytes + y*stride, 1, length, stdout) != length)
            throw Error("output failed");
}

// Keep the original --item-yuv protocol. Track frames add alpha and depth
// bit counts and append their visible monochrome rows in that order.
void write_yuv(const heif_image* image, int bits, bool track = false, const heif_image* depth = nullptr) {
    const int w = heif_image_get_width(image, heif_channel_Y);
    const int h = heif_image_get_height(image, heif_channel_Y);
    const auto layout = heif_image_get_chroma_format(image);
    const int chroma = layout == heif_chroma_420 ? 1 : layout == heif_chroma_422 ? 2 :
                       layout == heif_chroma_444 ? 3 : 0;
    if (w <= 0 || h <= 0 || uint64_t(w)*h > 142606336 || !chroma || (!track && chroma != 1))
        throw Error("unexpected planar layout");
    const int alpha_bits = heif_image_has_channel(image, heif_channel_Alpha)
        ? heif_image_get_bits_per_pixel_range(image, heif_channel_Alpha) : 0;
    const int depth_bits = depth ? heif_image_get_bits_per_pixel_range(depth, heif_channel_Y) : 0;
    if (std::printf("%d %d %d %d", w, h, bits, chroma) < 0 ||
        (track && std::printf(" %d %d", alpha_bits, depth_bits) < 0) ||
        std::putchar('\n') == EOF) throw Error("output failed");
    plane(image, heif_channel_Y, w, h, bits);
    for (auto ch : {heif_channel_Cb, heif_channel_Cr})
        plane(image, ch, chroma == 3 ? w : (w+1)/2, chroma == 1 ? (h+1)/2 : h, bits);
    if (track && alpha_bits) plane(image, heif_channel_Alpha, w, h, alpha_bits);
    if (depth) plane(depth, heif_channel_Y, w, h, depth_bits);
    if (std::fflush(stdout)) throw Error("output failed");
}

// Native AV1 branch of upstream sequence_vfr_durations.cc. Constant
// durations would hide an off-by-one in sample-to-picture association.
void write_vfr(uint32_t plays) {
    auto ctx = own(heif_context_alloc(), heif_context_free);
    heif_context_set_number_of_sequence_repetitions(ctx.get(), plays);
    heif_encoder* e = nullptr;
    check(heif_context_get_encoder_for_format(ctx.get(), heif_compression_AV1, &e));
    auto encoder = own(e, heif_encoder_release);
    heif_track* t = nullptr;
    check(heif_context_add_visual_sequence_track(ctx.get(), 64, 64, heif_track_type_image_sequence,
                                                 nullptr, nullptr, &t));
    auto track = own(t, heif_track_release);
    auto opts = own(heif_sequence_encoding_options_alloc(), heif_sequence_encoding_options_release);
    const unsigned ticks[] = {100, 250, 400};
    for (int i = 0; i < 3; ++i) {
        heif_image* im = nullptr;
        check(heif_image_create(64, 64, heif_colorspace_RGB, heif_chroma_interleaved_RGB, &im));
        auto image = own(im, heif_image_release);
        check(heif_image_add_plane(im, heif_channel_interleaved, 64, 64, 8));
        size_t stride = 0;
        auto* p = heif_image_get_plane2(im, heif_channel_interleaved, &stride);
        if (!p || stride < 192) throw Error("invalid RGB plane");
        for (int y = 0; y < 64; ++y) std::memset(p + y*stride, 60*(i+1), 192);
        heif_image_set_duration(im, ticks[i]);
        check(heif_track_encode_sequence_image(t, im, e, opts.get()));
    }
    check(heif_track_encode_end_of_sequence(t, e));
    heif_writer writer{};
    writer.writer_api_version = 1;
    writer.write = [](heif_context*, const void* bytes, size_t size, void*) -> heif_error {
        if (std::fwrite(bytes, 1, size, stdout) != size)
            return {heif_error_Encoding_error, heif_suberror_Cannot_write_output_data, "write failed"};
        return {heif_error_Ok, heif_suberror_Unspecified, nullptr};
    };
    check(heif_context_write(ctx.get(), &writer, nullptr));
    if (std::fflush(stdout)) throw Error("output failed");
}

void sequence(const std::vector<uint8_t>& data, bool packets, int cap) {
    auto ctx = own(heif_context_alloc(), heif_context_free);
    check(heif_context_read_from_memory_without_copy(ctx.get(), data.data(), data.size(), nullptr));
    const int count = heif_context_number_of_sequence_tracks(ctx.get());
    if (!heif_context_has_sequence(ctx.get()) || count < 1 || count > 32)
        throw Error("unexpected visual track count");
    uint32_t ids[32], id = 0, alpha_id = 0, depth_id = 0;
    heif_context_get_track_ids(ctx.get(), ids);
    for (int i = 0; i < count; ++i) {
        auto track = own(heif_context_get_track(ctx.get(), ids[i]), heif_track_release);
        const auto handler = heif_track_get_track_handler_type(track.get());
        if (handler == heif_track_type_image_sequence && !id) id = ids[i];
        else if (handler == heif_track_type_auxiliary) {
            auto urn = own(heif_track_get_auxiliary_info_type_urn(track.get()), heif_string_release);
            if (!std::strcmp(urn.get(), "urn:mpeg:mpegB:cicp:systems:auxiliary:alpha")) alpha_id = ids[i];
            else if (!std::strcmp(urn.get(), "urn:mpeg:mpegB:cicp:systems:auxiliary:depth")) depth_id = ids[i];
            else throw Error("unexpected auxiliary type");
        } else throw Error("unexpected visual track");
    }
    if (!id) throw Error("no picture track");
    auto t = own(heif_context_get_track(ctx.get(), id), heif_track_release);
    if (heif_track_get_id(t.get()) != id || bool(heif_track_has_alpha_channel(t.get())) != bool(alpha_id))
        throw Error("track mismatch");
    std::unique_ptr<heif_track, decltype(&heif_track_release)> aux(
        depth_id ? heif_context_get_track(ctx.get(), depth_id) : nullptr, heif_track_release);
    if (depth_id && (!aux || heif_track_get_timescale(aux.get()) != heif_track_get_timescale(t.get())))
        throw Error("depth clock mismatch");
    uint16_t w, h;
    check(heif_track_get_image_resolution(t.get(), &w, &h));
    if (std::printf("%u %u %u %u %" PRIu64 " %u\n", id, unsigned(w), unsigned(h),
                    heif_context_get_sequence_timescale(ctx.get()),
                    heif_context_get_sequence_duration(ctx.get()), heif_track_get_timescale(t.get())) < 0)
        throw Error("output failed");
    if (packets) {
        for (int i = 0; i <= 100; ++i) {
            if (cap && i == cap) return;
            heif_raw_sequence_sample* raw = nullptr;
            auto result = heif_track_get_next_raw_sequence_sample(t.get(), &raw);
            if (result.code == heif_error_End_of_sequence) return;
            check(result);
            auto sample = own(raw, heif_raw_sequence_sample_release);
            size_t size = 0;
            const auto* bytes = heif_raw_sequence_sample_get_data(raw, &size);
            if (!bytes || !size || size != heif_raw_sequence_sample_get_data_size(raw))
                throw Error("unexpected raw sample");
            if (std::printf("%u %zu\n", heif_raw_sequence_sample_get_duration(raw), size) < 0 ||
                std::fwrite(bytes, 1, size, stdout) != size) throw Error("output failed");
        }
        throw Error("too many samples");
    }
    if (std::printf("%u %u %u\n", heif_track_get_number_of_repetitions(t.get()), alpha_id, depth_id) < 0)
        throw Error("output failed");
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->ignore_sequence_editlist = cap == 0;
    opts->decoder_id = "dav1d";
    opts->num_codec_threads = 1;
    opts->strict_decoding = 1;
    opts->output_image_nclx_profile_passthrough = 1;
    // libheif supplies duration in track ticks. Reconstruct PTS on this
    // media timeline. Cap explicitly repeated runs to avoid unbounded output.
    uint64_t pts = 0;
    for (int i = 0; i <= 100; ++i) {
        if (cap && i == cap) return;
        heif_image* decoded = nullptr;
        auto result = heif_track_decode_next_image(t.get(), &decoded, heif_colorspace_undefined,
                                                   heif_chroma_undefined, opts.get());
        using Image = std::unique_ptr<heif_image, decltype(&heif_image_release)>;
        Image image(decoded, heif_image_release), depth_plane(nullptr, heif_image_release);
        if (aux) {
            heif_image* depth_image = nullptr;
            auto depth_result = heif_track_decode_next_image(aux.get(), &depth_image, heif_colorspace_undefined,
                                                            heif_chroma_undefined, opts.get());
            depth_plane.reset(depth_image);
            if (depth_result.code != result.code) throw Error("depth decode mismatch");
        }
        if (result.code == heif_error_End_of_sequence) return;
        check(result);
        if (!image) throw Error("missing color picture");
        const auto duration = heif_image_get_duration(decoded);
        const int depth = heif_image_get_bits_per_pixel_range(decoded, heif_channel_Y);
        if (!duration || (aux && (!depth_plane || heif_image_get_duration(depth_plane.get()) != duration)))
            throw Error("unexpected frame duration");
        if (std::printf("%" PRIu64 " %u ", pts, duration) < 0) throw Error("output failed");
        write_yuv(decoded, depth, true, depth_plane.get());
        pts += duration;
    }
    throw Error("too many frames");
}

void decode(const std::vector<uint8_t>& data, bool wide_rgba, heif_item_id id) {
    auto context = own(heif_context_alloc(), heif_context_free);
    heif_context_set_max_decoding_threads(context.get(), 0);
    check(heif_context_read_from_memory_without_copy(context.get(), data.data(), data.size(), nullptr));
    heif_image_handle* primary = nullptr;
    if (id) check(heif_context_get_image_handle(context.get(), id, &primary));
    else check(heif_context_get_primary_image_handle(context.get(), &primary));
    auto handle = own(primary, heif_image_handle_release);
    const int source_depth = heif_image_handle_get_luma_bits_per_pixel(primary);
    if (source_depth != 8 && source_depth != 10 && source_depth != 12)
        throw Error("unsupported bit depth");
    const bool alpha = heif_image_handle_has_alpha_channel(primary);
    if (wide_rgba && (source_depth != 8 || !alpha)) throw Error("expected 8-bit RGBA input");
    const int depth = wide_rgba ? 10 : source_depth;
    const int channels = alpha ? 4 : 3;
    const auto chroma = depth == 8
        ? (alpha ? heif_chroma_interleaved_RGBA : heif_chroma_interleaved_RGB)
        : (alpha ? heif_chroma_interleaved_RRGGBBAA_LE : heif_chroma_interleaved_RRGGBB_LE);
    auto opts = own(heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->decoder_id = "dav1d";
    opts->num_codec_threads = 1;
    opts->strict_decoding = 1;
    opts->ignore_transformations = 0;
    opts->convert_hdr_to_8bit = 0;
    heif_image* decoded = nullptr;
    if (id) {
        if (alpha) throw Error("expected opaque AV1 item");
        // Preserve source NCLX. A null output profile otherwise requests default color conversion.
        opts->output_image_nclx_profile_passthrough = 1;
        check(heif_decode_image(primary, &decoded, heif_colorspace_undefined, heif_chroma_undefined, opts.get()));
        auto planes = own(decoded, heif_image_release);
        return write_yuv(planes.get(), depth);
    }
    check(heif_decode_image(primary, &decoded, heif_colorspace_RGB, chroma, opts.get()));
    auto image = own(decoded, heif_image_release);

    constexpr auto plane = heif_channel_interleaved;
    const int w = heif_image_get_width(decoded, plane);
    const int h = heif_image_get_height(decoded, plane);
    const int bytes = channels * (depth == 8 ? 1 : 2);
    size_t stride = 0;
    const auto* pixels = heif_image_get_plane_readonly2(decoded, plane, &stride);
    if (!pixels || w <= 0 || h <= 0 || uint64_t(w) * h > 142606336 ||
        heif_image_get_chroma_format(decoded) != chroma || stride < size_t(w) * bytes ||
        heif_image_get_bits_per_pixel(decoded, plane) != 8 * bytes ||
        heif_image_get_bits_per_pixel_range(decoded, plane) != depth)
        throw Error("unexpected decoded layout");

    if (std::printf("%d %d %d %d\n", w, h, depth, channels) < 0) throw Error("output failed");
    const size_t row = size_t(w) * bytes;
    for (int y = 0; y < h; ++y) {
        if (std::fwrite(pixels + y * stride, 1, row, stdout) != row) throw Error("output failed");
    }
    if (std::fflush(stdout)) throw Error("output failed");
}
} // namespace

int main(int argc, char** argv) try {
    if (argc == 2 && (!std::strcmp(argv[1], "--vfr") || !std::strcmp(argv[1], "--vfr-loop"))) {
        Library library;
        write_vfr(!std::strcmp(argv[1], "--vfr") ? 1 : 3);
        return 0;
    }
    const bool packets = (argc == 2 || argc == 3) && !std::strcmp(argv[1], "--packets");
    const bool track = packets || ((argc == 2 || argc == 3) && !std::strcmp(argv[1], "--sequence"));
    int cap = 0;
    if (track && argc == 3) {
        const char* end = argv[2] + std::strlen(argv[2]);
        auto parsed = std::from_chars(argv[2], end, cap);
        if (parsed.ec != std::errc{} || parsed.ptr != end || cap < 1 || cap > 100) throw Error("bad cap");
    }
    const bool wide_rgba = argc == 2 && !std::strcmp(argv[1], "--wide-rgba");
    heif_item_id id = 0;
    if (argc == 3 && !std::strcmp(argv[1], "--item-yuv")) {
        const char* end = argv[2] + std::strlen(argv[2]);
        auto parsed = std::from_chars(argv[2], end, id);
        if (parsed.ec != std::errc{} || parsed.ptr != end || !id) throw Error("bad item ID");
    } else if (argc != 1 && !wide_rgba && !track) throw Error("expected --sequence, --packets, --wide-rgba, --item-yuv ID or no argument");
    struct stat st{};
    if (fstat(STDIN_FILENO, &st) || !S_ISREG(st.st_mode) ||
        st.st_size <= 0 || st.st_size > 256 * 1024 * 1024)
        throw Error("expected nonempty regular input up to 256 MiB");
    std::vector<uint8_t> data(static_cast<size_t>(st.st_size));
    if (std::fread(data.data(), 1, data.size(), stdin) != data.size())
        throw Error("incomplete input");
    Library library;
    require_dav1d();
    if (track) sequence(data, packets, cap);
    else decode(data, wide_rgba, id);
    return 0;
} catch (const std::exception& error) {
    std::fprintf(stderr, "%.180s\n", error.what());
    return 1;
}
