// SPDX-License-Identifier: LGPL-3.0-or-later
// Use just the visible bytes of each row. GDK does not promise padding in the final row.
#include <gdk-pixbuf/gdk-pixbuf.h>
#include <stdio.h>
int main(int argc, char **argv) {
  if (argc < 2) return 2;
  for (int i = 1; i < argc; i++) {
    GError *error = NULL;
    GdkPixbuf *image = gdk_pixbuf_new_from_file(argv[i], &error);
    if (!image) {
      fprintf(stderr, "%s\n", error ? error->message : "No image");
      g_clear_error(&error);
      return 1;
    }
    int w = gdk_pixbuf_get_width(image), h = gdk_pixbuf_get_height(image);
    int channels = gdk_pixbuf_get_n_channels(image);
    int stride = gdk_pixbuf_get_rowstride(image);
    GChecksum *checksum = g_checksum_new(G_CHECKSUM_SHA256);
    for (int y = 0; y < h; y++)
      g_checksum_update(checksum, gdk_pixbuf_get_pixels(image) + (size_t)y * stride, (size_t)w * channels);
    printf("%d,%d,%d,%s\n", w, h, channels, g_checksum_get_string(checksum));
    g_checksum_free(checksum);
    g_object_unref(image);
  }
}
