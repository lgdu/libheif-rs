// SPDX-License-Identifier: LGPL-3.0-or-later
#ifndef HEIF_RS_TILING_H
#define HEIF_RS_TILING_H

#include <stddef.h>
#include <stdint.h>
#include <libheif/heif.h>
#include <libheif/heif_experimental.h>

#ifdef __cplusplus
extern "C" {
#endif

// Optional libheif-rs extensions in builds with experimental-images.
// Supply exactly the extra axes declared at creation (at most 8), in
// tilC order. All coordinates are zero based. A null array is valid only
// for a two-dimensional image (count == 0). The array is borrowed for
// this call only. The original XY calls select zero on every extra axis.
//
// Use the handle from heif_context_add_tiled_image. Submit each tile
// once, in any order, before writing. The encoder and pixels remain
// owned by the caller.
LIBHEIF_API
heif_error heif_rs_context_add_image_tile_at(
    heif_context* ctx, heif_image_handle* handle, uint32_t x, uint32_t y,
    const uint32_t* coordinates, size_t count, const heif_image* image, heif_encoder* encoder);

// XY uses the same transformations as heif_image_handle_decode_image_tile.
// The returned tile is released with heif_image_release. On error *out
// is null. No current-slice state is stored on the handle.
LIBHEIF_API
heif_error heif_rs_image_handle_decode_image_tile_at(
    const heif_image_handle* handle, heif_image** out, heif_colorspace colorspace,
    heif_chroma chroma, const heif_decoding_options* options, uint32_t x, uint32_t y,
    const uint32_t* coordinates, size_t count);

#ifdef __cplusplus
}
#endif
#endif
