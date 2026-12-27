// SPDX-License-Identifier: LGPL-3.0-or-later
// Only fixture factories and bindings to C++-only heifio and wrapper methods.
// The Rust tests call the public C ABI directly and own all expected results.
#include <algorithm>
#include <cassert>
#include <cstring>
#include <cstdint>
#include <memory>
#include <map>
#include <string>
#include <vector>
#include <libheif/heif_cxx.h>
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>
#include "test_utils.h"
#include "sequence_file_builder.h"
#ifdef P162_ORACLE_IO
#include "heifio/decoder.h"
#include "heifio/decoder_png.h"
#include "heifio/decoder_tiff.h"
#include "heifio/exif.h"
#endif

using Bytes = std::vector<uint8_t>;
#define REQUIRE(x) do { if (!(x)) { fprintf(stderr, "fixture error %d %s\n", __LINE__, #x); std::abort(); }; } while (false)
#define INFO(x)
#define FAIL(x) std::abort()
heif_encoder* get_encoder_or_skip_test(heif_compression_format format) {
    heif_encoder* encoder = nullptr;
    REQUIRE(heif_context_get_encoder_for_format(nullptr, format, &encoder).code == heif_error_Ok);
    return encoder;
}
#include "builders.inc"

static Bytes fixture(const std::string& family, const int* p) {
    int n = p[0];
    if (family == "alpha") return alpha_cycle_deadlock::make(n);
    if (family == "parallel") return parallel_grid_deadlock::make(n);
    if (family == "overlay") return overlay_amplification::make(n);
    if (family == "group") return entity_groups::build_minimal_heif_with_bogus_grpl_child();
    if (family == "empty") return zero_length_memcpy::build_heif_with_empty_box_and_empty_item();
    if (family == "iden") return iden_declared_size::build_heif_with_iden(n, n);
    if (family == "error") {
        return error_item_decode::build_file_with_error_aux(
            std::string("urn:mpeg:mpegB:cicp:systems:auxiliary:") + (n ? "depth" : "alpha"));
    }
    if (family == "depth") {
        auto format = static_cast<heif_compression_format>(n);
        auto file = decoded_bit_depth_mismatch::encode_8bit_image(format);
        if (p[1]) decoded_bit_depth_mismatch::claim_10_bit(file, format);
        return file;
    }
    if (family == "j2k") {
        using namespace derived_images_shared_input_threads;
        const char* modes[] = {"iovl", "iden", "grid"};
        return build_file(encode_jpeg2000_image(), modes[n]);
    }
    if (family == "grid") {
        using namespace grid_tile_missing;
        if (n == 0) return build_heif_with_missing_grid_tile();
        if (n == 1) return build_heif_grid_with_irot270();
        return build_heif_grid_with_undecodable_tile();
    }
    if (family == "mirror") {
        const char* modes[] = {"imir", "irot", "clap"};
        return transformation_amplification::build_heif_with_mirrors(n, p[1], p[2], modes[p[3]]);
    }
    if (family == "tile") {
        using namespace tiling_combined_images;
        FileSpec spec;
        spec.rotate_180 = p[1];
        if (n == 790 && p[2]) spec.alpha.width = spec.alpha.height = 2;
        if (n == 839 || n == 899) {
            ItemSpec& untiled = p[2] ? spec.alpha : spec.color;
            untiled.tile_columns = untiled.tile_rows = 1;
            spec.clap = n == 899;
        }
        if (n == 934) spec.primary_is_iden = true;
        if (n == 964) return build_heif_grid_with_tile_alpha();
        if (n == 999) return build_heif_overlay(p[1]);
        return build_heif(spec);
    }
    if (family == "offset") {
        using namespace overlay_offsets;
        std::vector<Layer> layers;
        for (int i = 5; i < 5 + p[4]*3; i += 3) layers.push_back({p[i], p[i+1], bool(p[i+2])});
        return build_file(n, p[1], layers, p[2], p[3], p[14]);
    }
    if (family == "timing") return sequence_timing_overflow::make(n);
    if (family == "raw") return sequence_raw_sample_errors::make(n);
    if (family == "uri") return seqfile::build_sequence_file(sequence_urim_missing_uri::base_params());
    if (family == "endless") return sequence_no_decoder_output::build_endless_visual_sequence(n);
    std::abort();
}

// Files are copied at the boundary. The Rust runner isolates each test in its
// own process, so no fixture or global mock state can leak into another test.
extern "C" const uint8_t* make_fixture(const char* s, const int* p, size_t* size) {
    static thread_local Bytes data;
    data = fixture(s, p);
    *size = data.size();
    return data.data();
}
extern "C" void mock_start(int latency, int divisor, int multiplier) {
    sequence_no_decoder_output::start_mock_decoder(latency, divisor, multiplier);
}
extern "C" int mock_count() { return sequence_no_decoder_output::mock_num_pushed; }
extern "C" int copied_matrix() {
    try {
        heif::Image img;
        img.create(16, 16, heif_colorspace_RGB, heif_chroma_interleaved_RGBA);
        heif::ColorProfile_nclx nclx;
        nclx.set_matrix_coefficients(heif_matrix_coefficients_SMPTE_240M);
        img.set_nclx_color_profile(nclx);
        auto a = img.get_nclx_color_profile();
        heif::ColorProfile_nclx b(a);
        return b.get_matrix_coefficients();
    } catch (...) { return -1; }
}
#ifdef P162_ORACLE_IO
extern "C" InputImage* load_io(const char* filename, int bits, bool png, heif_image** image) {
    auto input = std::make_unique<InputImage>();
    auto err = png ? loadPNG(filename, bits, input.get()) : loadTIFF(filename, bits, input.get());
    if (err.code) return nullptr;
    *image = input->image.get();
    return input.release();
}
extern "C" void free_io(InputImage* input) { delete input; }
extern "C" int input_orientation(InputImage* input) { return input->orientation; }
extern "C" int read_orientation(const uint8_t* v, uint32_t n) {
    return read_exif_orientation_tag(v, n);
}
extern "C" void set_orientation(uint8_t* v, uint32_t n, uint16_t orientation) {
    modify_exif_orientation_tag_if_it_exists(v, n, orientation);
}
extern "C" void set_size(uint8_t* v, uint32_t n) {
    overwrite_exif_image_size_if_it_exists(v, n, 100, 200);
}
#endif
