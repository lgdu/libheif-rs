// SPDX-License-Identifier: LGPL-3.0-or-later
#define NAPI_VERSION 8
#include <node_api.h>
#include <libheif/heif.h>
#include <libheif/heif_items.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

enum kind {CTX, HANDLE, IMAGE};
struct box {enum kind type; void *p;};
static const napi_type_tag tag={0x3236444845494643ULL,0x5255535443415049ULL};
#define CHECK(expr) do{ if((expr)!=napi_ok){napi_throw_error(env,NULL,#expr);return NULL;} }while(0)
static napi_value number(napi_env env,int value){
    napi_value v;CHECK(napi_create_int32(env,value,&v));return v;
}
static napi_value string(napi_env env,const char *s){
    napi_value v;CHECK(napi_create_string_utf8(env,s?s:"",NAPI_AUTO_LENGTH,&v));return v;
}
static napi_value result(napi_env env,heif_error e){
    napi_value obj;CHECK(napi_create_object(env,&obj));
    CHECK(napi_set_named_property(env,obj,"code",number(env,e.code)));
    CHECK(napi_set_named_property(env,obj,"subcode",number(env,e.subcode)));
    CHECK(napi_set_named_property(env,obj,"message",string(env,e.message)));
    return obj;
}
static void release(struct box *b){
    if(!b->p)return;
    switch(b->type){
        case CTX:heif_context_free(b->p);break;
        case HANDLE:heif_image_handle_release(b->p);break;
        case IMAGE:heif_image_release(b->p);break;
    }
    b->p=NULL;
}
static void finalize(napi_env env,void *data,void *hint){
    (void)env;(void)hint;release(data);free(data);
}
static napi_value wrap(napi_env env,enum kind type,void *p){
    napi_value obj;
    struct box *b=malloc(sizeof *b);
    if(!b||!p){free(b);struct box tmp={type,p};release(&tmp);napi_throw_error(env,NULL,"allocation");return NULL;}
    *b=(struct box){type,p};
    if(napi_create_external(env,b,finalize,NULL,&obj)!=napi_ok){
        finalize(env,b,NULL);napi_throw_error(env,NULL,"external");return NULL;
    }
    CHECK(napi_type_tag_object(env,obj,&tag));
    return obj;
}
static napi_value ids(napi_env env,heif_context *c,int all){
    int n=all?heif_context_get_number_of_items(c):heif_context_get_number_of_top_level_images(c);
    if(n<0||n>1000000){napi_throw_range_error(env,NULL,"item count");return NULL;}
    heif_item_id *list=calloc(n+1,sizeof *list);
    if(!list){napi_throw_error(env,NULL,"allocation");return NULL;}
    int m=all?heif_context_get_list_of_item_IDs(c,list,n):heif_context_get_list_of_top_level_image_IDs(c,list,n);
    napi_value a;
    napi_status status=napi_create_array(env,&a);
    for(int k=0;k<m&&status==napi_ok;k++){
        napi_value v;
        status=napi_create_uint32(env,list[k],&v);
        if(status==napi_ok)status=napi_set_element(env,a,k,v);
    }
    free(list);CHECK(status);return a;
}
static napi_value decode(napi_env env,heif_image_handle *h,int space,int chroma){
    heif_image *img=NULL;
    heif_error rc=heif_decode_image(h,&img,space,chroma,NULL);
    if(rc.code)return result(env,rc);
    napi_value obj,a,owner=wrap(env,IMAGE,img);
    if(!owner)return NULL;
    CHECK(napi_create_object(env,&obj));
    CHECK(napi_create_array(env,&a));
    CHECK(napi_set_named_property(env,obj,"image",owner));
    CHECK(napi_set_named_property(env,obj,"channels",a));
#define NUM(o,key,v) CHECK(napi_set_named_property(env,o,key,number(env,v)))
    NUM(obj,"width",heif_image_handle_get_width(h));
    NUM(obj,"height",heif_image_handle_get_height(h));
    NUM(obj,"colorspace",heif_image_get_colorspace(img));
    NUM(obj,"chroma",heif_image_get_chroma_format(img));
    int j=0;
    for(int k=0;k<=10;k++){
        if(k>6&&k<10)continue;
        if(!heif_image_has_channel(img,k))continue;
        int stride=0;
        const uint8_t *p=heif_image_get_plane_readonly(img,k,&stride);
        int w=heif_image_get_width(img,k),height=heif_image_get_height(img,k);
        int bits=heif_image_get_bits_per_pixel(img,k);
        size_t active=(size_t)w*((bits+7)/8);
        if(!p||height<=0||w<=0||stride<=0||bits<=0||active>(size_t)stride){
            napi_throw_range_error(env,NULL,"plane");return NULL;
        }
        napi_value channel,bytes;void *dst=NULL;
        CHECK(napi_create_object(env,&channel));
        CHECK(napi_create_buffer(env,(size_t)stride*height,&dst,&bytes));
        // Copy only visible bytes and zero padding. A JS view can outlive the image.
        memset(dst,0,(size_t)stride*height);
        for(int y=0;y<height;y++)memcpy((uint8_t*)dst+(size_t)y*stride,p+(size_t)y*stride,active);
        NUM(channel,"id",k);NUM(channel,"stride",stride);NUM(channel,"width",w);NUM(channel,"height",height);
        NUM(channel,"bits_per_pixel",heif_image_get_bits_per_pixel_range(img,k));
        CHECK(napi_set_named_property(env,channel,"data",bytes));
        CHECK(napi_set_element(env,a,j++,channel));
    }
    return obj;
}
static napi_value call(napi_env env,napi_callback_info info){
    size_t n=4; napi_value v[4]={NULL};int op;
    CHECK(napi_get_cb_info(env,info,&n,v,NULL,NULL));
    CHECK(napi_get_value_int32(env,v[0],&op));
    switch(op){
        case 0:return string(env,heif_get_version());
        case 1:return number(env,heif_get_version_number());
        case 2:return wrap(env,CTX,heif_context_alloc());
        case 3:{
            void *p;size_t len;CHECK(napi_get_buffer_info(env,v[1],&p,&len));
            if(len>INT32_MAX){napi_throw_range_error(env,NULL,"size");return NULL;}
            return number(env,heif_check_filetype(p,(int)len));
        }
    }
    struct box *box=NULL;bool ok=false;
    CHECK(napi_check_object_type_tag(env,v[1],&tag,&ok));
    if(!ok){napi_throw_type_error(env,NULL,"invalid libheif object");return NULL;}
    CHECK(napi_get_value_external(env,v[1],(void**)&box));
    enum kind expected=op==30?IMAGE:op>=20?HANDLE:CTX;
    if(!box||box->type!=expected||!box->p){napi_throw_error(env,NULL,"invalid or released handle");return NULL;}
    void *p=box->p;
    uint32_t id=0;
    if(op==9||(op>=12&&op<=17))CHECK(napi_get_value_uint32(env,v[2],&id));
    switch(op){
        case 4:case 20:case 30:release(box);return number(env,0);
        case 5:{
            void *buf;size_t len;CHECK(napi_get_buffer_info(env,v[2],&buf,&len));
            return result(env,heif_context_read_from_memory(p,buf,len,NULL));
        }
        case 6:return number(env,heif_context_get_number_of_top_level_images(p));
        case 7:case 11:return ids(env,p,op==11);
        case 8:case 9:{
            heif_image_handle *h=NULL;
            heif_error e=op==8?heif_context_get_primary_image_handle(p,&h):heif_context_get_image_handle(p,id,&h);
            return e.code?result(env,e):wrap(env,HANDLE,h);
        }
        case 10:return number(env,heif_context_get_number_of_items(p));
        case 12:{
            uint32_t t=heif_item_get_item_type(p,id);
            const char s[]={t>>24,t>>16,t>>8,t,0};
            return string(env,s);
        }
        case 13:return string(env,heif_item_get_mime_item_content_type(p,id));
        case 14:return string(env,heif_item_get_mime_item_content_encoding(p,id));
        case 15:return string(env,heif_item_get_uri_item_uri_type(p,id));
        case 16:return string(env,heif_item_get_item_name(p,id));
        case 17:return number(env,heif_item_is_item_hidden(p,id));
        case 21:return number(env,heif_image_handle_get_width(p));
        case 22:return number(env,heif_image_handle_get_height(p));
        case 23:return number(env,heif_image_handle_is_primary_image(p));
        case 24:return number(env,heif_image_handle_has_alpha_channel(p));
        case 25:return number(env,heif_image_handle_is_premultiplied_alpha(p));
        case 26:{
            int s,ch;CHECK(napi_get_value_int32(env,v[2],&s));CHECK(napi_get_value_int32(env,v[3],&ch));
            return decode(env,p,s,ch);
        }
    }
    napi_throw_error(env,NULL,"unknown operation");return NULL;
}
static napi_value init(napi_env env,napi_value exports){
    napi_value fn;
    CHECK(napi_create_function(env,"call",NAPI_AUTO_LENGTH,call,NULL,&fn));
    CHECK(napi_set_named_property(env,exports,"call",fn));return exports;
}
NAPI_MODULE(libheif_bridge,init)
