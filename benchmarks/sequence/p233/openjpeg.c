// SPDX-License-Identifier: LGPL-3.0-or-later
// Independent, file-based OpenJPEG control. Preserve the raw signed int32
// values before any packing done by libheif's or Rust's adapter.
#include <openjpeg.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
int main(int argc, char **argv) {
    if (argc != 3) return 2;
    int jp2 = !strcmp(argv[1], "jp2");
    opj_dparameters_t params;
    opj_set_default_decoder_parameters(&params);
    opj_stream_t *stream = opj_stream_create_default_file_stream(argv[2],OPJ_TRUE);
    opj_codec_t *decoder = opj_create_decompress(jp2 ? OPJ_CODEC_JP2 : OPJ_CODEC_J2K);
    opj_image_t *image = NULL;
    int ret = 1;
    if (!stream || !decoder ||
        !opj_setup_decoder(decoder,&params) ||
        !opj_read_header(stream,decoder,&image) ||
        !opj_decode(decoder,stream,image) ||
        !opj_end_decompress(decoder,stream) ||
        image->numcomps != (jp2 ? 4u:1u)) goto done;
    for (unsigned i=0;i<image->numcomps;++i) {
        opj_image_comp_t *comp=&image->comps[i];
        if (!comp->data || comp->w!=33 || comp->h!=16) goto done;
        fprintf(stderr,"%u.%u.%u ",comp->prec,comp->sgnd,comp->alpha);
        if (fwrite(comp->data,sizeof(int32_t),33*16,stdout)!=33*16) goto done;
    }
    ret=0;
done:
    if (image) opj_image_destroy(image);
    if (decoder) opj_destroy_codec(decoder);
    if (stream) opj_stream_destroy(stream);
    return ret;
}
