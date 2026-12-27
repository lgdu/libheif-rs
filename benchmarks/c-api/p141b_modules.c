// SPDX-License-Identifier: LGPL-3.0-or-later
// A unique registration ID ensures that built-in encoders and decoders
// cannot shadow the callback tables from the upstream shared modules.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>
enum { N = 8 };
static void write_track(heif_context *ctx, heif_encoder_plugin *ep, int gop, const char *file) {
    ep->priority = 10000;
    ep->id_name = "p141b-external";
    OK(heif_register_encoder_plugin(ep));
    const heif_encoder_descriptor *desc = NULL;
    assert(heif_get_encoder_descriptors(ep->compression_format, ep->id_name, &desc, 1)==1);
    assert(!strcmp(heif_encoder_descriptor_get_id_name(desc), ep->id_name));
    heif_encoder *enc = NULL;
    OK(heif_context_get_encoder(ctx, desc, &enc));
    OK(heif_encoder_set_lossy_quality(enc, 75));
    heif_track_options *o = heif_track_options_alloc();
    heif_track_options_set_timescale(o, 1000);
    heif_context_set_sequence_timescale(ctx, 1000);
    heif_sequence_encoding_options *so = heif_sequence_encoding_options_alloc();
    so->gop_structure = gop;
    heif_track *t = NULL;
    OK(heif_context_add_visual_sequence_track(ctx, 64, 64, heif_track_type_video, o, so, &t));
    for (int i=0; i<N; ++i) {
        heif_image *im = NULL;
        OK(heif_image_create(64,64,heif_colorspace_YCbCr,heif_chroma_420,&im));
        for (int plane=0; plane<3; ++plane) {
            size_t stride;
            int n=plane?32:64;
            OK(heif_image_add_plane(im, plane, n,n,8));
            uint8_t *p=heif_image_get_plane2(im, plane, &stride);
            assert(p && stride >= (size_t)n);
            for(int y=0;y<n;++y) for(int x=0;x<n;++x)
                p[y*stride+x]=(uint8_t)(32+(x*3+y+plane*17+i*8)%190);
        }
        heif_image_set_duration(im,40+i);
        OK(heif_track_encode_sequence_image(t, im, enc, so));
        heif_image_release(im);
    }
    OK(heif_track_encode_end_of_sequence(t,enc));
    OK(heif_context_write_to_file(ctx, file));
    heif_encoder_release(enc);
    heif_track_release(t);
    heif_track_options_release(o);
    heif_sequence_encoding_options_release(so);
}
static void read_track(heif_context *ctx, heif_decoder_plugin *dp, const char *file) {
    dp->id_name="p141b-reader";
    OK(heif_register_decoder_plugin(dp));
    OK(heif_context_read_from_file(ctx,file,NULL));
    heif_track *t=heif_context_get_track(ctx,0);
    assert(t);
    heif_decoding_options *opts=heif_decoding_options_alloc();
    opts->decoder_id=dp->id_name;
    for(int i=0; i<N; ++i) {
        heif_image *im=NULL;
        OK(heif_track_decode_next_image(t,&im,heif_colorspace_undefined,heif_chroma_undefined,opts));
        unsigned hash=2166136261u;
        for (int j=0;j<3;++j) {
            size_t stride;
            const uint8_t *plane=heif_image_get_plane_readonly2(im,j,&stride);
            int n=j?32:64;
            assert(plane && stride>=(size_t)n);
            for(int y=0;y<n;++y) for(int x=0;x<n;++x)
                hash=(hash^plane[y*stride+x])*16777619u;
        }
        printf("%u.%08x ",heif_image_get_duration(im),hash);
        heif_image_release(im);
    }
    heif_image *im=NULL;
    assert(heif_track_decode_next_image(t,&im,heif_colorspace_undefined,heif_chroma_undefined,opts).code==heif_error_End_of_sequence);
    heif_decoding_options_free(opts);
    heif_track_release(t);
}
int main(int argc,char **argv) {
    assert(argc==5);
    init(argv[1]);
    void *handle=dlopen(argv[2],RTLD_NOW);
    if(!handle){fprintf(stderr,"%s\n",dlerror());return 2;}
    const heif_plugin_info *info=dlsym(handle,"plugin_info");
    assert(info && info->version==1);
    heif_context *ctx=heif_context_alloc();
    heif_encoder_plugin enc;
    heif_decoder_plugin dec;
    if(info->type==heif_plugin_type_encoder) {
        enc=*(const heif_encoder_plugin*)info->plugin;
        write_track(ctx,&enc,atoi(argv[3]),argv[4]);
    }else{
        assert(info->type==heif_plugin_type_decoder);
        dec=*(const heif_decoder_plugin*)info->plugin;
        read_track(ctx,&dec,argv[4]);
    }
    heif_context_free(ctx);
    heif_deinit();
    dlclose(handle);
    return 0;
}
