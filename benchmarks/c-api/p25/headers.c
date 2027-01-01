// SPDX-License-Identifier: LGPL-3.0-or-later
// A client of *unmodified* provisional and plugin headers. No Rust extensions.
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void objects(void) {
    heif_error* errors[] = {&heif_error_ok, &heif_error_unsupported_parameter, &heif_error_invalid_parameter_value};
    const char* messages[] = {"Success", "Unsupported encoder parameter", "Invalid parameter value"};
    for (unsigned i=0; i<3; ++i) {
        heif_error e = *errors[i];
        assert((int)e.code == (i ? 5 : 0) && (int)e.subcode == (i ? (int)i + 2004 : 0));
        assert(strcmp(e.message, messages[i]) == 0);
        printf("%d/%d%s", (int)e.code, (int)e.subcode, i==2 ? "\n" : ",");
    }
    assert(errors[0] != &heif_error_success);
    errors[0]->code = heif_error_Usage_error;
    assert(heif_error_success.code == heif_error_Ok);
    errors[0]->code = heif_error_Ok;
}

#if HEIF_ENABLE_EXPERIMENTAL_FEATURES
#include <libheif/heif_experimental.h>
#include <libheif/heif_properties.h>
#include <arpa/inet.h>

#define OK(expr) do { heif_error status = (expr); if (status.code) { \
  fprintf(stderr,"%d: %d/%d %s\n", __LINE__,status.code,status.subcode,status.message); exit(2); } } while (0)
#define CHECK(expr, a, b) do { heif_error err = (expr); assert(err.code == (a) && err.subcode == (b)); } while(0)
typedef heif_property_camera_intrinsic_matrix K;
typedef heif_property_camera_extrinsic_matrix E;

static void values(const K* m) {
    double fx=0, fy=0, cx=0, cy=0, s=0;
    OK(heif_property_camera_intrinsic_matrix_get_focal_length(m,128,96,&fx,&fy));
    OK(heif_property_camera_intrinsic_matrix_get_principal_point(m,128,96,&cx,&cy));
    OK(heif_property_camera_intrinsic_matrix_get_skew(m,&s));
    double x=0,y=0;
    OK(heif_property_camera_intrinsic_matrix_get_focal_length(m,256,192,NULL,&y));
    OK(heif_property_camera_intrinsic_matrix_get_principal_point(m,256,192,&x,NULL));
    assert(x == 2*cx && y == 2*fy);
    printf("%.17g,%.17g,%.17g,%.17g,%.17g\n",fx,fy,cx,cy,s);
}

static void write_item(heif_context* c, const char* path, int av1, int variant) {
    heif_encoder* enc=NULL;
    OK(heif_context_get_encoder_for_format(c,av1 ? heif_compression_AV1 : heif_compression_HEVC,&enc));
    heif_image* p=NULL;
    OK(heif_image_create(128,96,heif_colorspace_YCbCr,heif_chroma_420,&p));
    for (int i=0;i<3;i++) {
        enum heif_channel ch = (enum heif_channel)(heif_channel_Y+i);
        int w=i?64:128,h=i?48:96;
        OK(heif_image_add_plane(p,ch,w,h,8));
        size_t stride;
        uint8_t* d=heif_image_get_plane2(p,ch,&stride);
        assert(d && stride >= (unsigned)w);
        for(int y=0;y<h;++y) memset(d+y*stride,90+i*35+y/4,w);
    }
    heif_image_handle* handle=NULL;
    OK(heif_context_encode_image(c,p,enc,NULL,&handle));
    heif_item_id id=heif_image_handle_get_item_id(handle);
    K* a=NULL;
    CHECK(heif_item_get_property_camera_intrinsic_matrix(c,id,0,&a),2,116);
    a=heif_property_camera_intrinsic_matrix_alloc();
    assert(a);
    switch (variant) {
    case 0: heif_property_camera_intrinsic_matrix_set_simple(a,128,96,160,64,48); break;
    case 1: heif_property_camera_intrinsic_matrix_set_full(a,128,96,160,192,54,-9,0.5); break;
    case 2: heif_property_camera_intrinsic_matrix_set_full(a,128,96,160,160,-31,64,0); break;
    case 3: heif_property_camera_intrinsic_matrix_set_full(a,128,96,177.123,89.71,30.21,51.12,-0.073); break;
    default: abort();
    }
    values(a);
    heif_property_id n=0;
    OK(heif_item_add_property_camera_intrinsic_matrix(c,id,a,&n));
    assert(n);
    heif_property_camera_intrinsic_matrix_release(a);
    uint32_t pose[]={htonl(47),htonl(21),htonl((uint32_t)-5),htonl((uint32_t)-13),
                     htonl(0x0800f000),htonl(0x10000000),htonl(0x00050000)};
    heif_property_id pos=0;
    OK(heif_item_add_raw_property(c,id,heif_fourcc('c','m','e','x'),NULL,(const uint8_t*)pose,26,0,&pos));
    assert(pos && pos!=n);
    OK(heif_context_write_to_file(c,path));
    heif_image_handle_release(handle);
    heif_image_release(p);
    heif_encoder_release(enc);
}

static void read_item(heif_context* c, const char* path) {
    OK(heif_context_read_from_file(c,path,NULL));
    heif_item_id id=0;
    OK(heif_context_get_primary_image_ID(c,&id));
    heif_property_id k=0,e=0;
    assert(heif_item_get_properties_of_type(c,id,heif_fourcc('c','m','i','n'),&k,1)==1 && k);
    assert(heif_item_get_properties_of_type(c,id,heif_fourcc('c','m','e','x'),&e,1)==1 && e);
    K *a=NULL,*b=NULL;
    E *p=NULL,*q=NULL;
    CHECK(heif_item_get_property_camera_intrinsic_matrix(c,id,e,&a),5,2007);
    CHECK(heif_item_get_property_camera_extrinsic_matrix(c,id,k,&p),5,2007);
    CHECK(heif_item_get_property_camera_intrinsic_matrix(c,id,999,&a),5,2007);
    CHECK(heif_item_get_property_camera_extrinsic_matrix(c,id,0,NULL),5,2001);
    CHECK(heif_property_camera_intrinsic_matrix_get_skew(NULL,NULL),5,2001);
    assert(!a && !p);
    OK(heif_item_get_property_camera_intrinsic_matrix(c,id,0,&a));
    OK(heif_item_get_property_camera_intrinsic_matrix(c,id,k,&b));
    OK(heif_item_get_property_camera_extrinsic_matrix(c,id,0,&p));
    OK(heif_item_get_property_camera_extrinsic_matrix(c,id,e,&q));
    assert(a && b && p && q && a!=b && p!=q);
    heif_context_free(c);
    values(a); values(b);
    heif_property_camera_intrinsic_matrix_release(a);
    heif_property_camera_intrinsic_matrix_release(b);
    for(int i=0;i<2;++i) {
        E* current=i?q:p;
        double rot[9];
        int32_t v[3];
        uint32_t wcs;
        OK(heif_property_camera_extrinsic_matrix_get_rotation_matrix(current,rot));
        OK(heif_property_camera_extrinsic_matrix_get_position_vector(current,v));
        OK(heif_property_camera_extrinsic_matrix_get_world_coordinate_system_id(current,&wcs));
        assert(v[0]==21 && v[1]==-5 && v[2]==-13 && wcs==5);
        printf("%d,%d,%d,%u",v[0],v[1],v[2],wcs);
        for(int j=0;j<9;++j) printf(",%.15g",rot[j]);
        putchar('\n');
        heif_property_camera_extrinsic_matrix_release(current);
    }
    heif_property_camera_intrinsic_matrix_release(NULL);
    heif_property_camera_extrinsic_matrix_release(NULL);
}
#endif

int main(int argc,char** argv) {
    objects();
    if(argc==1) return 0;
#if HEIF_ENABLE_EXPERIMENTAL_FEATURES
    assert(argc==2 || argc==4);
    OK(heif_init(NULL));
    heif_context *c=heif_context_alloc();
    assert(c);
    if(argc==2) read_item(c,argv[1]);
    else {
        write_item(c,argv[1],atoi(argv[2]),atoi(argv[3]));
        heif_context_free(c);
    }
    heif_deinit();
    return 0;
#else
    (void)argv;
    return 1;
#endif
}
