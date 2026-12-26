// SPDX-License-Identifier: LGPL-3.0-or-later
// Link only into the selected upstream Catch2 fixture generators. Record
// each original HEIF input, then forward it unchanged to the real reader.
#include <libheif/heif.h>
#include <cstdio>
#include <cstdlib>

extern "C" heif_error __real_heif_context_read_from_memory_without_copy(
    heif_context*, const void*, size_t, const heif_reading_options*);

extern "C" heif_error __wrap_heif_context_read_from_memory_without_copy(
    heif_context* ctx, const void* data, size_t size, const heif_reading_options* options) {
  static unsigned index = 0;
  char filename[64];
  std::snprintf(filename, sizeof(filename), "%03u.heif", index++);
  FILE* file = std::fopen(filename, "wb");
  if (!file || std::fwrite(data, 1, size, file) != size || std::fclose(file)) {
    std::abort();
  }
  return __real_heif_context_read_from_memory_without_copy(ctx, data, size, options);
}
