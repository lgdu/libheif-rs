// SPDX-License-Identifier: LGPL-3.0-or-later
// Keep the same tmap parser, colour math, thread budget and timing boundary
// as the HEIC reference. Only the explicit codec selection changes.
#include <libheif/heif.h>
#include <cstring>
#include <stdexcept>

// The plugin registry can fall back to another decoder when an ID is
// unavailable. Check the pinned plugin before starting the timed section.
static heif_error init_av1(heif_init_params* params) {
    if (std::strcmp(heif_get_version(), "1.23.7") || heif_get_version_number() != LIBHEIF_NUMERIC_VERSION)
        throw std::runtime_error("expected libheif 1.23.7");
    const auto result = heif_init(params);
    if (result.code != heif_error_Ok) return result;
    const heif_decoder_descriptor* codecs[16];
    const int n = heif_get_decoder_descriptors(heif_compression_AV1, codecs, 16);
    for (int i = 0; i < n; ++i) {
        const char* id = heif_decoder_descriptor_get_id_name(codecs[i]);
        if (id && !std::strcmp(id, "dav1d")) return result;
    }
    heif_deinit();
    throw std::runtime_error("missing dav1d decoder");
}

static heif_error decode_av1(const heif_image_handle* handle, heif_image** decoded,
                             heif_colorspace space, heif_chroma chroma,
                             heif_decoding_options* options) {
    options->decoder_id = "dav1d";
    return heif_decode_image(handle, decoded, space, chroma, options);
}

#define AVIF_GAIN_REFERENCE 1
#define heif_init init_av1
#define heif_decode_image decode_av1
#include "../heic-iso/reference.cc"
#undef heif_decode_image
#undef heif_init
