// SPDX-License-Identifier: LGPL-3.0-or-later
#include "author.h"
#include <libheif/heif_plugin.h>
static const char *name(void){return "fixture decoder";}
static int supports(heif_compression_format f){return f==heif_compression_AV1?1:0;}
static int supports2(const heif_decoder_plugin_compressed_format_description *d){return supports(d->format);}
static int calls;
static heif_error create(void **out){*out=&calls;return heif_error_success;}
static heif_error create2(void **out,const heif_decoder_plugin_options *opts){
    assert(opts->format==heif_compression_AV1);
    assert(opts->strict_decoding && opts->num_threads==2 && opts->limits);
    return create(out);
}
static void destroy(void *p){assert(p==&calls);}
static heif_error push(void *p,const void *b,size_t n){
    assert(p==&calls&&b&&n>0);calls++;return heif_error_success;
}
static heif_error push2(void *p,const void *b,size_t n,uintptr_t u){(void)u;return push(p,b,n);}
static heif_error flush(void *p){assert(p==&calls);return heif_error_success;}
static heif_error decode(void *p,heif_image **out){
    assert(p==&calls&&calls);
    OK(heif_image_create(64,64,heif_colorspace_monochrome,0,out));
    OK(heif_image_add_plane(*out,0,64,64,8));
    int stride;uint8_t *y=heif_image_get_plane(*out,0,&stride);
    fill(y,stride,64,64,1);return heif_error_success;
}
static heif_error next(void *p,heif_image **out,const heif_security_limits *l){(void)l;return decode(p,out);}
static heif_error next2(void *p,heif_image **out,uintptr_t *u,const heif_security_limits *l){
    if(u)*u=0;
    return next(p,out,l);
}
static heif_decoder_plugin decoder={
    .plugin_api_version=6,.id_name="fixture-decode",.get_plugin_name=name,
    .does_support_format=supports,.does_support_format2=supports2,
    .new_decoder=create,.new_decoder2=create2,.free_decoder=destroy,
    .push_data=push,.push_data2=push2,.flush_data=flush,
    .decode_image=decode,.decode_next_image=next,.decode_next_image2=next2
};
static heif_decoder_plugin legacy;
static void registry(const char *file){
    heif_decoder_plugin bad={.plugin_api_version=99};
    heif_encoder_plugin invalid={.plugin_api_version=99};
    assert(heif_register_decoder_plugin(&bad).subcode==2003);
    assert(heif_register_encoder_plugin(&invalid).subcode==2003);
    legacy=decoder;legacy.id_name="fixture-legacy";
    OK(heif_register_decoder(NULL,&legacy));
    OK(heif_register_decoder_plugin(&decoder));
    const heif_decoder_descriptor *d[64];
    int n=heif_get_decoder_descriptors(4,NULL,0);
    assert(n>=3&&n<=64&&heif_get_decoder_descriptors(4,d,64)==n);
    int matches=0;
    for(int i=0;i<n;i++){
        const char *id=heif_decoder_descriptor_get_id_name(d[i]);
        assert(heif_decoder_descriptor_get_name(d[i]));
        if(id&&!strncmp(id,"fixture-",8))matches++;
    }
    assert(matches==2);
    heif_context *c=heif_context_alloc();
    OK(heif_context_read_from_file(c,file,NULL));
    heif_image_handle *h=NULL;OK(heif_context_get_primary_image_handle(c,&h));
    heif_decoding_options *o=heif_decoding_options_alloc();o->decoder_id="fixture-decode";
    o->strict_decoding=1;o->num_codec_threads=2;
    heif_image *i=NULL;OK(heif_decode_image(h,&i,heif_colorspace_monochrome,0,o));
    int stride;const uint8_t *y=heif_image_get_plane_readonly(i,0,&stride);
    assert(y&&stride>=64&&y[2*stride+1]==17&&calls>0);
    heif_image_release(i);heif_decoding_options_free(o);heif_image_handle_release(h);heif_context_free(c);
    puts("registry 2 callbacks 1");
}
static void library(const char *file,const char *dir){
    const char *const *dirs=heif_get_plugin_directories();
    assert(dirs&&dirs[0]);heif_free_plugin_directories(dirs);
    // The upstream implementation closes its DSO before unregistering
    // the descriptor. Keep the client reference until it returns.
#ifdef _WIN32
    HMODULE anchor=LoadLibraryA(file);assert(anchor);
#else
    void *anchor=dlopen(file,RTLD_NOW);assert(anchor);
#endif
    const heif_plugin_info *p=NULL;
    OK(heif_load_plugin(file,&p));
    assert(p&&p->type==heif_plugin_type_encoder);
    const heif_encoder_descriptor *d=NULL;
    assert(heif_get_encoder_descriptors(4,"fixture",&d,1)==1);
    assert(!strcmp(heif_encoder_descriptor_get_name(d),"fixture encoder"));
    heif_context *c=heif_context_alloc();heif_encoder *e=NULL;
    OK(heif_context_get_encoder(c,d,&e));OK(heif_encoder_set_lossy_quality(e,75));
    assert(!strcmp(heif_encoder_get_name(e),"fixture encoder"));
    heif_encoder_release(e);heif_context_free(c);
    OK(heif_unload_plugin(p));
    assert(!heif_get_encoder_descriptors(4,"fixture",NULL,0));
    const heif_plugin_info *entries[4]={0};
    int n=0;OK(heif_load_plugins(dir,entries,&n,4));
    assert(n==1&&entries[0]&&!entries[1]);OK(heif_unload_plugin(entries[0]));
#ifdef _WIN32
    assert(FreeLibrary(anchor));
#else
    assert(!dlclose(anchor));
#endif
    puts("module loaded selected released unloaded");
}
int main(int argc,char **argv){
    assert(argc==3||argc==4);init(argv[1]);
    if(!strcmp(argv[2],"paths")){
        const char *const *paths=heif_get_plugin_directories();
        assert(paths);
        for(int i=0;paths[i];i++)printf("path [%s]\n",paths[i]);
        heif_free_plugin_directories(paths);
        int n=-1;
        const heif_plugin_info *p[1]={NULL};
        OK(heif_load_plugins("",p,&n,1));
        assert(n==0 && p[0]==NULL);
    }else if(argc==3)registry(argv[2]);else library(argv[2],argv[3]);
    heif_deinit();
}
