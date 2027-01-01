// SPDX-License-Identifier: LGPL-3.0-or-later
// Harness for the two disabled cases in upstream tests/encode.cc.
#include <libheif/heif.h>
#include <cassert>
#include <cstdio>
#include <cstring>

static heif_context* encoders;
static heif_encoder* get_encoder_or_skip_test(heif_compression_format codec) {
    heif_encoder* e = nullptr;
    assert(heif_context_get_encoder_for_format(encoders, codec, &e).code == heif_error_Ok && e);
    return e;
}

#include "helpers.inc"

// The original allocation helper leaves the contents unspecified.
// Initialize active samples explicitly before passing them to an encoder.
static int pattern;
static heif_image* prepare() {
    heif_image* img = createImage_RRGGBB_BE();
    if (!img) return nullptr;
    size_t stride;
    auto ch = heif_channel_interleaved;
    assert(heif_image_get_width(img,ch)==256 && heif_image_get_height(img,ch)==256);
    assert(heif_image_get_bits_per_pixel_range(img,ch)==10);
    uint8_t* plane=heif_image_get_plane2(img,ch,&stride);
    assert(plane && stride >= 1536);
    for(int y=0;y<256;++y) {
        auto p=plane+y*stride;
        for(int x=0;x<256;++x) for(int c=0;c<3;++c) {
            unsigned value = pattern==0 ? 0 : pattern==1 ? 1023 : (17*x+5*y+137*c)%1024;
            *p++=uint8_t(value>>8);
            *p++=uint8_t(value);
        }
    }
    return img;
}

#define REQUIRE(test) assert(test)
#define CASE_NAME_IMPL(n) test_##n
#define CASE_NAME(n) CASE_NAME_IMPL(n)
#define TEST_CASE(name,tags) static void CASE_NAME(__LINE__)()
#define createImage_RRGGBB_BE() prepare()
#include "cases.inc"
#undef createImage_RRGGBB_BE

int main() {
    assert(heif_init(nullptr).code==heif_error_Ok);
    encoders = heif_context_alloc();
    assert(encoders);
    for (pattern=0;pattern<3;++pattern) {
        test_87();
        std::printf("87,%d,ok\n",pattern);
        test_96();
        std::printf("96,%d,ok\n",pattern);
    }
    heif_context_free(encoders);
    heif_deinit();
}
