// SPDX-License-Identifier: LGPL-3.0-or-later
// Unmodified provisional libheif declarations, including two grid construction paths.
#include <libheif/heif.h>
#include <libheif/heif_experimental.h>
#include <array>
#include <cassert>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

static void check(heif_error e) {
    if (e.code) {
        std::fprintf(stderr, "%d/%d %s\n", e.code, e.subcode, e.message);
        std::exit(1);
    }
}

static heif_image* image(int width, int height, int seed) {
    heif_image* p = nullptr;
    check(heif_image_create(width, height, heif_colorspace_YCbCr, heif_chroma_420, &p));
    for (auto ch : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
        int step = ch == heif_channel_Y ? 1 : 2;
        check(heif_image_add_plane(p, ch, width / step, height / step, 8));
        size_t stride = 0;
        uint8_t* data = heif_image_get_plane2(p, ch, &stride);
        for (int y=0; y<height/step; ++y)
            for (int x=0; x<width/step; ++x)
                data[stride*y+x] = uint8_t(x*7+y*11+seed*13+int(ch)*73);
    }
    return p;
}

static void emit(heif_context* c, const char* path, int av1, int mode, int unified) {
    heif_encoder* encoder = nullptr;
    heif_context_set_unif(c, unified);
    check(heif_context_get_encoder_for_format(c, av1 ? heif_compression_AV1 : heif_compression_HEVC, &encoder));
    check(heif_encoder_set_lossless(encoder, 1));
    heif_item_id ids[3]{};
    for (int i=0;i<3;++i) {
        unsigned w = 96U << i, h = 64U << i;
        heif_image_handle* handle = nullptr;
        if (!mode || (i == 0 && mode < 3)) {
            auto frame = image(w,h,i);
            check(heif_context_encode_image(c,frame,encoder,nullptr,&handle));
            heif_image_release(frame);
        } else {
            unsigned columns = w/64, rows = h/64;
            if (i==0) columns=1;
            unsigned tw = w/columns;
            std::vector<heif_image*> tiles;
            for (unsigned j=0;j<columns*rows;++j) tiles.push_back(image(tw,64,25*i+j));
            if (mode%2) {
                // heif_tiling.cc in 1.23.7 consumes columns before rows,
                // despite the argument names in the header.
                check(heif_context_encode_grid(c,tiles.data(),columns,rows,encoder,nullptr,&handle));
            } else {
                check(heif_context_add_grid_image(c,w,h,columns,rows,nullptr,&handle));
                for (unsigned j=0;j<columns*rows;++j)
                    check(heif_context_add_image_tile(c,handle,j%columns,j/columns,tiles[j],encoder));
            }
            for(auto t:tiles) heif_image_release(t);
            // A group requires the actual dimensions. Some writers only
            // populate their grid specification when a file is reopened.
            heif_image_tiling t{};
            check(heif_image_handle_get_image_tiling(handle,0,&t));
            if (t.image_width!=w || t.image_height!=h || t.num_columns!=columns || t.num_rows!=rows) {
                check(heif_context_set_primary_image(c,handle));
                check(heif_context_write_to_file(c,path));
                heif_context* saved=heif_context_alloc();
                heif_image_handle* current=nullptr;
                check(heif_context_read_from_file(saved,path,nullptr));
                check(heif_context_get_primary_image_handle(saved,&current));
                heif_image_tiling actual{};
                check(heif_image_handle_get_image_tiling(current,0,&actual));
                assert(actual.image_width==w && actual.image_height==h);
                assert(actual.num_rows==rows && actual.num_columns==columns);
                std::printf("pending,%d,%u,%u,%u,%u,%u,%u,%u,%u\n",i,t.image_width,t.image_height,
                            t.num_rows,t.num_columns,w,h,rows,columns);
                heif_image_handle_release(current);
                heif_context_free(saved);
                heif_image_handle_release(handle);
                heif_encoder_release(encoder);
                return;
            }
        }
        ids[i]=heif_image_handle_get_item_id(handle);
        if(i==2) check(heif_context_set_primary_image(c,handle));
        heif_image_handle_release(handle);
    }
    heif_item_id order[]={ids[1],ids[2],ids[0]}, group = 0;
    heif_error empty = heif_context_add_pyramid_entity_group(c,order,0,&group);
    assert(empty.code==heif_error_Usage_error && empty.subcode==heif_suberror_Invalid_parameter_value && !group);
    check(heif_context_add_pyramid_entity_group(c,order,3,&group));
    check(heif_context_write_to_file(c,path));
    std::printf("written,%u,%u,%u,%u\n",group,ids[0],ids[1],ids[2]);
    heif_encoder_release(encoder);
}

static void consume(heif_context* c, const char* path, unsigned group) {
    check(heif_context_read_from_file(c,path,nullptr));
    int n = 0;
    assert(!heif_context_get_pyramid_entity_group_info(c,group,nullptr));
    assert(!heif_context_get_pyramid_entity_group_info(c,group+1000,&n));
    auto p = heif_context_get_pyramid_entity_group_info(c,group,&n);
    assert(p && n==3);
    auto second = heif_context_get_pyramid_entity_group_info(c,group,&n);
    assert(second && second!=p && n==3);
    for(int i=0;i<3;++i) {
        heif_image_handle* h=nullptr;
        check(heif_context_get_image_handle(c,p[i].layer_image_id,&h));
        heif_image* frame = nullptr;
        check(heif_decode_image(h,&frame,heif_colorspace_YCbCr,heif_chroma_420,nullptr));
        for (auto ch : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr}) {
            int step = ch == heif_channel_Y ? 1 : 2;
            int w = (96<<i)/step, rows = (64<<i)/step;
            assert(heif_image_get_width(frame,ch)==w && heif_image_get_height(frame,ch)==rows);
            size_t stride = 0;
            auto plane = heif_image_get_plane_readonly2(frame,ch,&stride);
            assert(plane && stride>=size_t(w));
            for (int y=0;y<rows;++y) assert(std::fwrite(plane+stride*y,1,w,stdout)==size_t(w));
        }
        heif_image_release(frame);
        heif_image_handle_release(h);
    }
    heif_context_free(c);
    heif_pyramid_layer_info_release(p);
    for(int i=0;i<3;++i) {
        const auto& x=second[i];
        std::printf("%u,%u,%u,%u\n",x.layer_image_id,unsigned(x.layer_binning),x.tile_rows_in_layer,x.tile_columns_in_layer);
    }
    heif_pyramid_layer_info_release(second);
    heif_pyramid_layer_info_release(nullptr);
}

int main(int argc,char** argv) {
    check(heif_init(nullptr));
    heif_context* c=heif_context_alloc();
    if (argc==5) {
        emit(c,argv[1],std::atoi(argv[2]),std::atoi(argv[3]),std::atoi(argv[4]));
        heif_context_free(c);
    } else {
        assert(argc==3);
        consume(c,argv[1],std::atoi(argv[2]));
    }
    heif_deinit();
}
