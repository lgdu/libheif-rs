// SPDX-License-Identifier: LGPL-3.0-or-later
// Embind needs complete types to register the three opaque pointer classes.
// Their storage is owned by Rust. Never infer field offsets or allocate them
// in C++. The explicit C release API and the JS ownership adapter manage them.
#include <libheif/heif.h>
struct heif_context {};
struct heif_image_handle {};
struct heif_image {};

// The header uses this private helper from libheif's C++ implementation.
#include <string>
static std::string fourcc_to_string(uint32_t type) {
    std::string result(4, '\0');
    for (int i = 0; i < 4; ++i)
        result[i] = static_cast<char>((type >> (24 - 8 * i)) & 255);
    return result;
}
// Even when a caller uses Embind's clone()/delete() directly, the final
// owner must dispatch to the Rust API. Never use C++ delete on a Rust object.
#include <emscripten/bind.h>
namespace emscripten::internal {
template<> void raw_destructor<heif_context>(heif_context* p) { heif_context_free(p); }
template<> void raw_destructor<heif_image_handle>(heif_image_handle* p) { heif_image_handle_release(p); }
template<> void raw_destructor<heif_image>(heif_image* p) { heif_image_release(p); }
}
#include "heif_embind.h"
