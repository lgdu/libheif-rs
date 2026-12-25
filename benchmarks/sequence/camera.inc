// SPDX-License-Identifier: LGPL-3.0-or-later
#ifdef CHECK_EXPERIMENTAL_CAMERA
#include <libheif/heif_experimental.h>

// These getters are not exported from the release .so. Only enable them
// when linking the optional benchmark against the upstream build objects.
static void check_experimental_camera(heif_context* ctx,const double* rotation) {
    heif_property_id id=0;
    auto type=static_cast<heif_item_property_type>(heif_fourcc('c','m','e','x'));
    if (heif_item_get_properties_of_type(ctx,1,type,&id,1)!=1)
        throw std::runtime_error("cmex property ID");
    heif_property_camera_extrinsic_matrix* m=nullptr;
    check(heif_item_get_property_camera_extrinsic_matrix(ctx,1,id,&m));
    auto prop=own(m,heif_property_camera_extrinsic_matrix_release);
    int32_t position[3];
    uint32_t world=0;
    double r[9];
    check(heif_property_camera_extrinsic_matrix_get_position_vector(m,position));
    check(heif_property_camera_extrinsic_matrix_get_world_coordinate_system_id(m,&world));
    check(heif_property_camera_extrinsic_matrix_get_rotation_matrix(m,r));
    if (position[0]!=-1025 || position[1]!=0 || position[2]!=17 || world!=0xf0000042u ||
        !std::equal(r,r+9,rotation))
        throw std::runtime_error("experimental pose mismatch");
}
#endif

static void camera_write(heif_context* ctx,bool av1,const char* path,int mode) {
    auto enc=get_encoder(ctx,av1,-1);
    heif_image* im=nullptr;
    check(heif_image_create(64,64,heif_colorspace_YCbCr,heif_chroma_420,&im));
    auto photo=own(im,heif_image_release);
    planes(im,8,false,true,64,64);
    heif_image_handle* h=nullptr;
    check(heif_context_encode_image(ctx,im,enc.get(),nullptr,&h));
    auto primary=own(h,heif_image_handle_release);
    for (auto type : {heif_fourcc('c','m','i','n'),heif_fourcc('c','m','e','x')}) {
        uint32_t len;
        std::cin.read(reinterpret_cast<char*>(&len),4);
        if (len>64) throw std::runtime_error("fixture size");
        std::vector<uint8_t> data(len);
        std::cin.read(reinterpret_cast<char*>(data.data()),len);
        heif_property_id prop=0;
        check(heif_item_add_raw_property(ctx,1,type,nullptr,data.data(),len,0,&prop));
    }
    camera_transforms(ctx,mode);
    check(heif_context_write_to_file(ctx,path));
}

static void camera_read(heif_context* ctx,const char* path) {
    check(heif_context_read_from_file(ctx,path,nullptr));
    heif_image_handle* h=nullptr;
    check(heif_context_get_primary_image_handle(ctx,&h));
    auto primary=own(h,heif_image_handle_release);
    if (!heif_image_handle_has_camera_extrinsic_matrix(h))
        throw std::runtime_error("cmex missing");
    heif_camera_extrinsic_matrix* p=nullptr;
    check(heif_image_handle_get_camera_extrinsic_matrix(h,&p));
    auto pose=own(p,heif_camera_extrinsic_matrix_release);
    double r[9];
    check(heif_camera_extrinsic_matrix_get_rotation_matrix(p,r));
#ifdef CHECK_EXPERIMENTAL_CAMERA
    check_experimental_camera(ctx,r);
#endif
    heif_camera_intrinsic_matrix m{};
    check(heif_image_handle_get_camera_intrinsic_matrix(h,&m));
    std::cout << std::setprecision(17);
    for (auto v:r) std::cout << v << ' ';
    std::cout << m.focal_length_x << ' ' << m.skew << ' ' << m.principal_point_x
              << " 0 " << m.focal_length_y << ' ' << m.principal_point_y << " 0 0 1 ";
    heif_image* im=nullptr;
    check(heif_decode_image(h,&im,heif_colorspace_YCbCr,heif_chroma_420,nullptr));
    auto photo=own(im,heif_image_release);
    region_plane(im,false);
}
