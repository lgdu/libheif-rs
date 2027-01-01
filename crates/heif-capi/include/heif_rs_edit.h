// SPDX-License-Identifier: LGPL-3.0-or-later
#ifndef HEIF_RS_EDIT_H
#define HEIF_RS_EDIT_H

#include <libheif/heif.h>

#ifdef __cplusplus
extern "C" {
#endif

// Optional extension in builds with WITH_IMPORTED_WRITEBACK. Detach an
// Exif, MIME (including XMP) or URI block from an imported image. Obtain a
// new owner handle after each edit. A different context or an older revision
// cannot delete an item whose ID may have been reused. Other owners keep
// their copy. No input bytes are modified. Unreferenced mdat payloads can
// remain in the output, so this is not a privacy scrubber.
LIBHEIF_API
heif_error heif_rs_context_remove_metadata(heif_context* ctx,
                                           const heif_image_handle* owner,
                                           heif_item_id metadata_id);

#ifdef __cplusplus
}
#endif
#endif
