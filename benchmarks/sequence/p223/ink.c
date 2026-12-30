// SPDX-License-Identifier: LGPL-3.0-or-later
// Compare two chroma reconstruction filters on the same four-component packet.
#include <stdio.h>
#include <stdlib.h>
#include <jpeglib.h>

int main(int argc, char **argv) {
    if (argc != 3)
        return 2;
    struct jpeg_decompress_struct jpeg = {0};
    struct jpeg_error_mgr errors;
    jpeg.err = jpeg_std_error(&errors);
    FILE *file = fopen(argv[1], "rb");
    if (!file)
        return 2;
    jpeg_create_decompress(&jpeg);
    jpeg_stdio_src(&jpeg, file);
    if (jpeg_read_header(&jpeg, TRUE) != JPEG_HEADER_OK || jpeg.num_components != 4)
        return 2;
    jpeg.do_fancy_upsampling = atoi(argv[2]) ? TRUE : FALSE;
    jpeg.out_color_space = JCS_CMYK;
    if (!jpeg_start_decompress(&jpeg) || jpeg.output_components != 4)
        return 2;
    JSAMPARRAY row =
        (*jpeg.mem->alloc_sarray)((j_common_ptr)&jpeg, JPOOL_IMAGE, 4 * jpeg.output_width, 1);
    while (jpeg.output_scanline < jpeg.output_height) {
        if (jpeg_read_scanlines(&jpeg, row, 1) != 1)
            return 2;
        if (fwrite(row[0], 4, jpeg.output_width, stdout) != jpeg.output_width)
            return 2;
    }
    if (!jpeg_finish_decompress(&jpeg))
        return 2;
    jpeg_destroy_decompress(&jpeg);
    return fclose(file) != 0;
}
