// SPDX-License-Identifier: LGPL-3.0-or-later
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <assert.h>
#include <stdlib.h>
static const char *name(void){return "fixture encoder";}
static heif_error create(void **out){
    *out=calloc(1,sizeof(int));
    assert(*out);
    return heif_error_success;
}
static heif_error quality(void *p,int n){
    *(int*)p=n;return heif_error_success;
}
static const heif_encoder_parameter **parameters(void *p){
    (void)p;static const heif_encoder_parameter *list[]={NULL};return list;
}
static heif_encoder_plugin encoder={
    .plugin_api_version=4,.compression_format=heif_compression_AV1,.id_name="fixture",
    .priority=1,.supports_lossy_compression=1,.get_plugin_name=name,
    .new_encoder=create,.free_encoder=free,.set_parameter_quality=quality,.list_parameters=parameters
};
#ifdef _WIN32
__declspec(dllexport)
#endif
heif_plugin_info plugin_info={1,heif_plugin_type_encoder,&encoder,NULL};
