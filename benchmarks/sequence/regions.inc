// SPDX-License-Identifier: LGPL-3.0-or-later
#include <libheif/heif_regions.h>
#include <iomanip>

static void camera_transforms(heif_context* ctx,int mode) {
    auto prop=[&](uint32_t kind,const uint8_t* data,size_t n) {
        heif_property_id p=0;
        check(heif_item_add_raw_property(ctx,1,kind,nullptr,data,n,1,&p));
    };
    const uint8_t crop[]={0,0,0,48,0,0,0,1,0,0,0,42,0,0,0,1,
                          255,255,255,254,0,0,0,1,255,255,255,253,0,0,0,1};
    auto clap=[&](){prop(heif_fourcc('c','l','a','p'),crop,sizeof(crop));};
    auto rot=[&](){
        uint8_t n=mode%4;
        if(n) prop(heif_fourcc('i','r','o','t'),&n,1);
    };
    auto mirror=[&](){
        if(mode/4%3) {
            uint8_t n=mode/4%3-1;
            prop(heif_fourcc('i','m','i','r'),&n,1);
        }
    };
    if(mode>=24) {mirror();rot();clap();}
    else {if(mode>=12) clap();rot();mirror();}
}

static void write_regions(heif_context* ctx, bool av1, const char* path, int mode) {
    auto enc = get_encoder(ctx,av1,-1);
    heif_image* im=nullptr;
    check(heif_image_create(64,64,heif_colorspace_YCbCr,heif_chroma_420,&im));
    auto photo=own(im,heif_image_release);
    planes(im,8,false,true,64,64);
    heif_image_handle* h=nullptr;
    check(heif_context_encode_image(ctx,im,enc.get(),nullptr,&h));
    auto primary=own(h,heif_image_handle_release);
    camera_transforms(ctx,mode);

    heif_image* m=nullptr;
    check(heif_image_create(13,3,heif_colorspace_monochrome,heif_chroma_monochrome,&m));
    auto mask=own(m,heif_image_release);
    check(heif_image_add_plane(m,heif_channel_Y,13,3,8));
    size_t stride=0;
    auto* data=heif_image_get_plane2(m,heif_channel_Y,&stride);
    for(int i=0;i<39;++i) data[i/13*stride+i%13]=uint8_t(i*37+11);
    heif_encoder* me=nullptr;
    check(heif_context_get_encoder_for_format(ctx,heif_compression_mask,&me));
    auto mask_enc=own(me,heif_encoder_release);
    heif_image_handle* mh=nullptr;
    check(heif_context_encode_image(ctx,m,me,nullptr,&mh));
    auto handle=own(mh,heif_image_handle_release);
    heif_region_item* r=nullptr;
    check(heif_image_handle_add_region_item(h,32,16,&r));
    auto item=own(r,heif_region_item_release);
    check(heif_region_item_add_region_point(r,7,5,nullptr));
    check(heif_region_item_add_region_rectangle(r,-2,3,10,7,nullptr));
    check(heif_region_item_add_region_ellipse(r,5,9,4,2,nullptr));
    const int32_t poly[]={3,6,10,1,-4,9}, line[]={2,7,8,6};
    check(heif_region_item_add_region_polygon(r,poly,3,nullptr));
    const uint8_t packed[]={0x83,0x62};
    check(heif_region_item_add_region_inline_mask_data(r,2,1,5,3,packed,2,nullptr));
    check(heif_region_item_add_region_referenced_mask(r,-1,4,0,0,heif_image_handle_get_item_id(mh),nullptr));
    check(heif_region_item_add_region_inline_mask(r,6,2,11,4,m,nullptr));
    check(heif_region_item_add_region_polyline(r,line,2,nullptr));
    check(heif_image_handle_add_region_item(h,64,64,&r));
    auto other=own(r,heif_region_item_release);
    check(heif_region_item_add_region_point(r,-40000,70000,nullptr));
    check(heif_context_write_to_file(ctx,path));
}

static void region_plane(heif_image* im,bool mask) {
    int w=heif_image_get_width(im,heif_channel_Y),h=heif_image_get_height(im,heif_channel_Y);
    int bits=heif_image_get_bits_per_pixel_range(im,heif_channel_Y);
    size_t stride=0;
    auto p=heif_image_get_plane_readonly2(im,heif_channel_Y,&stride);
    if(!p||w<=0||h<=0||(bits!=8&&bits!=10&&bits!=12&&bits!=16)) throw std::runtime_error("region plane");
    std::cout<<w<<" "<<h;
    if(mask) std::cout<<" "<<bits;
    std::cout<<"\n";
    for(int y=0;y<h;++y) std::cout.write(reinterpret_cast<const char*>(p+stride*y),w*((bits+7)/8));
}

static void read_regions(heif_context* ctx,const char* path) {
    check(heif_context_read_from_file(ctx,path,nullptr));
    heif_image_handle* h=nullptr;
    check(heif_context_get_primary_image_handle(ctx,&h));
    auto primary=own(h,heif_image_handle_release);
    uint32_t ids[2]{};
    if(heif_context_get_number_of_top_level_images(ctx)!=1 || heif_image_handle_get_item_id(h)!=1 ||
       heif_image_handle_get_number_of_region_items(h)!=2 ||
       heif_image_handle_get_list_of_region_item_ids(h,ids,2)!=2)
        throw std::runtime_error("region item count");
    heif_image* im=nullptr;
    check(heif_decode_image(h,&im,heif_colorspace_YCbCr,heif_chroma_420,nullptr));
    auto photo=own(im,heif_image_release);
    region_plane(im,false);
    std::cout<<std::setprecision(17);
    for(auto id:ids) {
        heif_region_item* a=nullptr;
        check(heif_context_get_region_item(ctx,id,&a));
        auto item=own(a,heif_region_item_release);
        uint32_t w=0,hgt=0;
        heif_region_item_get_reference_size(a,&w,&hgt);
        int n=heif_region_item_get_number_of_regions(a);
        std::vector<heif_region*> regions(n);
        if(heif_region_item_get_list_of_regions(a,regions.data(),n)!=n) throw std::runtime_error("region list");
        std::cout<<heif_region_item_get_id(a)<<" "<<w<<" "<<hgt<<" "<<n<<"\n";
        for(auto r:regions) {
            auto k=heif_region_get_type(r);
            int32_t x=0,y=0;
            double u=0,v=0,b=0,c=0;
            std::cout<<int(k)<<" ";
            if(k==0) {
                check(heif_region_get_point(r,&x,&y));
                check(heif_region_get_point_transformed(r,1,&u,&v));
                std::cout<<x<<" "<<y<<" "<<u<<" "<<v<<"\n";
            } else if(k==1||k==2) {
                check((k==1?heif_region_get_rectangle:heif_region_get_ellipse)(r,&x,&y,&w,&hgt));
                check((k==1?heif_region_get_rectangle_transformed:heif_region_get_ellipse_transformed)(r,1,&u,&v,&b,&c));
                std::cout<<x<<" "<<y<<" "<<w<<" "<<hgt<<" "<<u<<" "<<v<<" "<<b<<" "<<c<<"\n";
            } else if(k==3||k==6) {
                int count=(k==3?heif_region_get_polygon_num_points:heif_region_get_polyline_num_points)(r);
                std::vector<int32_t> p(2*count);
                std::vector<double> q(2*count);
                check((k==3?heif_region_get_polygon_points:heif_region_get_polyline_points)(r,p.data()));
                check((k==3?heif_region_get_polygon_points_transformed:heif_region_get_polyline_points_transformed)(r,1,q.data()));
                std::cout<<count;
                for(int i=0;i<2*count;i+=2) std::cout<<" "<<p[i]<<" "<<p[i+1]<<" "<<q[i]<<" "<<q[i+1];
                std::cout<<"\n";
            } else if(k==4||k==5) {
                if(k==4) {
                    heif_item_id ref=0;
                    check(heif_region_get_referenced_mask_ID(r,&x,&y,&w,&hgt,&ref));
                    std::cout<<x<<" "<<y<<" "<<w<<" "<<hgt<<" "<<ref<<"\n";
                } else {
                    std::vector<uint8_t> bytes(heif_region_get_inline_mask_data_len(r));
                    check(heif_region_get_inline_mask_data(r,&x,&y,&w,&hgt,bytes.data()));
                    std::cout<<x<<" "<<y<<" "<<w<<" "<<hgt<<" "<<bytes.size()<<"\n";
                    std::cout.write(reinterpret_cast<const char*>(bytes.data()),bytes.size());
                }
                heif_image* mask=nullptr;
                auto err=heif_region_get_mask_image(r,&x,&y,&w,&hgt,&mask);
                if(k==4 && err.subcode==heif_suberror_Unsupported_color_conversion) {
                    // libheif cannot always convert a YCbCr mask to mono. Verify
                    // the native Y plane and report that distinction to the driver.
                    heif_item_id ref=0;
                    check(heif_region_get_referenced_mask_ID(r,&x,&y,&w,&hgt,&ref));
                    heif_image_handle* handle=nullptr;
                    check(heif_context_get_image_handle(ctx,ref,&handle));
                    auto source=own(handle,heif_image_handle_release);
                    check(heif_decode_image(handle,&mask,heif_colorspace_YCbCr,heif_chroma_420,nullptr));
                    std::cerr<<"NATIVE_Y_AFTER_3003\n";
                } else check(err);
                auto plane=own(mask,heif_image_release);
                region_plane(mask,true);
            } else throw std::runtime_error("region kind");
        }
        heif_region_release_many(regions.data(),n);
    }
}
