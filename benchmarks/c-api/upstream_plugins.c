// SPDX-License-Identifier: LGPL-3.0-or-later
// Load unmodified upstream libaom plugins. Select the new descriptor by
// identity, even if the provider has a built-in AV1 encoder with the same ID.
#include "author.h"
#include <libheif/heif_plugin.h>
#include <openssl/evp.h>

static void write_avif(heif_context *c, const heif_encoder_descriptor *descriptor, const char *path) {
    heif_encoder *enc=NULL;
    OK(heif_context_get_encoder(c,descriptor,&enc));
    OK(heif_encoder_set_lossy_quality(enc,80));
    heif_image *i=NULL;
    OK(heif_image_create(64,64,heif_colorspace_YCbCr,heif_chroma_420,&i));
    for(int plane=0;plane<3;plane++){
        int n=plane?32:64,stride;
        OK(heif_image_add_plane(i,plane,n,n,8));
        uint8_t *p=heif_image_get_plane(i,plane,&stride);
        assert(p&&stride>=n);
        fill(p,stride,n,n,1);
    }
    heif_image_handle *h=NULL;
    OK(heif_context_encode_image(c,i,enc,NULL,&h));
    OK(heif_context_write_to_file(c,path));
    heif_image_handle_release(h);
    heif_image_release(i);
    heif_encoder_release(enc);
}
static void read_avif(heif_context *c,const char *path) {
    OK(heif_context_read_from_file(c,path,NULL));
    heif_image_handle *h=NULL;
    OK(heif_context_get_primary_image_handle(c,&h));
    heif_decoding_options *opt=heif_decoding_options_alloc();
    opt->decoder_id="aom";
    heif_image *i=NULL;
    OK(heif_decode_image(h,&i,heif_colorspace_undefined,heif_chroma_undefined,opt));
    EVP_MD_CTX *ctx=EVP_MD_CTX_new();
    assert(ctx&&EVP_DigestInit_ex(ctx,EVP_sha256(),NULL));
    for(int plane=0;plane<3;plane++){
        int n=plane?32:64,stride;
        assert(heif_image_get_width(i,plane)==n && heif_image_get_height(i,plane)==n);
        const uint8_t *p=heif_image_get_plane_readonly(i,plane,&stride);
        assert(p&&stride>=n);
        for(int y=0;y<n;y++)assert(EVP_DigestUpdate(ctx,p+y*stride,n));
    }
    unsigned char digest[32];
    assert(EVP_DigestFinal_ex(ctx,digest,NULL));
    EVP_MD_CTX_free(ctx);
    for(int k=0;k<32;k++) printf("%02x",digest[k]);
    puts("");
    heif_image_release(i);
    heif_decoding_options_free(opt);
    heif_image_handle_release(h);
}
int main(int argc,char **argv) {
    assert(argc==5);
    init(argv[1]);
    void *anchor=dlopen(argv[3],RTLD_NOW);
    if(!anchor){fprintf(stderr,"%s\n",dlerror());return 2;}
    int write=!strcmp(argv[2],"write");
    const heif_encoder_descriptor *before[32],*after[32];
    int n=heif_get_encoder_descriptors(4,NULL,before,32);
    const heif_plugin_info *plugin=NULL;
    OK(heif_load_plugin(argv[3],&plugin));
    assert(plugin);
    heif_context *ctx=heif_context_alloc();
    if(write){
        assert(plugin->type==heif_plugin_type_encoder);
        assert(heif_get_encoder_descriptors(4,NULL,after,32)==n+1);
        const heif_encoder_descriptor *added=NULL;
        for(int i=0;i<=n;i++){
            int seen=0;
            for(int j=0;j<n;j++)if(after[i]==before[j])seen=1;
            if(!seen)added=after[i];
        }
        assert(added&&!strcmp(heif_encoder_descriptor_get_id_name(added),"aom"));
        write_avif(ctx,added,argv[4]);
    }else{
        assert(plugin->type==heif_plugin_type_decoder);
        read_avif(ctx,argv[4]);
    }
    heif_context_free(ctx);
    OK(heif_unload_plugin(plugin));
    heif_deinit();
    dlclose(anchor);
}
