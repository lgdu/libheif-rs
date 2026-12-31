// SPDX-License-Identifier: LGPL-3.0-or-later
// Cross-read actual CLI output. Ignore plane padding and local component IDs,
// retain every visible component, site, gain, bit width and sample duration.
#include "../author.h"
#include <libheif/heif_components.h>
#include <libheif/heif_uncompressed.h>
#include <libheif/heif_sequences.h>
#include <libheif/heif_omaf.h>

static void label(const char *s) {
    printf(" %s\n", s ? s : "-");
    if (s) heif_string_release(s);
}

static void tracks(heif_context *ctx) {
    uint32_t ids[4];
    int n = heif_context_number_of_sequence_tracks(ctx);
    assert(n > 0 && n <= 4);
    heif_context_get_track_ids(ctx, ids);
    printf("movie %d %u %llu\n", n, heif_context_get_sequence_timescale(ctx),
           (unsigned long long)heif_context_get_sequence_duration(ctx));
    for (int i = 0; i < n; ++i) {
        heif_track *t = heif_context_get_track(ctx,ids[i]);
        assert(t);
        unsigned type = heif_track_get_track_handler_type(t);
        printf("entry %08x %08x %u %u",type,
               heif_track_get_sample_entry_type_of_first_cluster(t),
               heif_track_get_timescale(t),heif_track_get_number_of_repetitions(t));
        label(heif_track_get_gimi_track_content_id(t));
        if (type == heif_track_type_metadata) {
            const char *uri = NULL;
            OK(heif_track_get_urim_sample_entry_uri_of_first_cluster(t,&uri));
            label(uri);
            int j = 0;
            for (;;) {
                heif_raw_sequence_sample *s = NULL;
                heif_error r = heif_track_get_next_raw_sequence_sample(t,&s);
                if (r.code == heif_error_End_of_sequence) break;
                OK(r);
                size_t len;
                const uint8_t *data = heif_raw_sequence_sample_get_data(s,&len);
                assert(j < 2 && len == 4 && data);
                printf("data %u ",heif_raw_sequence_sample_get_duration(s));
                for (int k = 0; k < 4; ++k) {
                    assert(data[k] == 1+4*j+k);
                    printf("%02x",data[k]);
                }
                putchar('\n');
                heif_raw_sequence_sample_release(s);
                ++j;
            }
            assert(j == 2);
        }
        heif_track_release(t);
    }
}

static void frame(heif_image *img, int timed) {
    uint32_t ids[16];
    uint32_t n = heif_image_get_number_of_used_components(img);
    assert(n && n <= 16);
    heif_image_get_used_component_ids(img, ids);
    printf("image %d %d %u\n", heif_image_get_primary_width(img),
           heif_image_get_primary_height(img), timed ? heif_image_get_duration(img) : 0);
    if (timed) {
        printf("projection %d",heif_image_get_omaf_image_projection(img));
        label(heif_image_get_gimi_sample_content_id(img));
    }
    int planes = 0;
    for (uint32_t i = 0; i < n; ++i) {
        uint32_t id = ids[i];
        uint32_t w = heif_image_get_component_width(img, id);
        uint32_t h = heif_image_get_component_height(img, id);
        if (!w && !h) continue; // cpat references are not stored samples
        int depth = heif_image_get_component_bits_per_pixel(img, id);
        int kind = heif_image_get_component_type(img, id);
        assert(w && h && depth > 0 && depth <= 16);
        printf("component %d %u %u %d\n", kind, w, h, depth);
        if (kind == heif_cmpd_component_type_filter_array) {
            uint16_t sx, sy;
            heif_bayer_pattern_pixel pixels[16];
            assert(heif_image_get_bayer_pattern_size(img,id,&sx,&sy));
            assert(sx && sy && (unsigned)sx*sy <= 16);
            OK(heif_image_get_bayer_pattern(img,id,pixels));
            printf("pattern %u %u", sx, sy);
            for (int j = 0; j < sx*sy; ++j) {
                int site = heif_image_get_component_type(img,pixels[j].component_id);
                assert(pixels[j].component_gain == 1.0f);
                printf(" %d",site);
            }
            putchar('\n');
        }
        size_t stride;
        const uint8_t *p = heif_image_get_component_readonly(img,id,&stride);
        size_t bytes = w * (depth > 8 ? 2U : 1U);
        assert(p && stride >= bytes);
        for (uint32_t y = 0; y < h; ++y) assert(fwrite(p+y*stride,1,bytes,stdout) == bytes);
        ++planes;
    }
    assert(planes);
    heif_image_release(img);
}

int main(int argc, char **argv) {
    assert(argc == 3 || (argc == 4 && !strcmp(argv[3], "passthrough"))
           || (argc == 5 && !strcmp(argv[3], "passthrough") && !strcmp(argv[4], "ffmpeg")));
    init(argv[1]);
    heif_context *ctx = heif_context_alloc();
    assert(ctx);
    OK(heif_context_read_from_file(ctx,argv[2],NULL));
    if (heif_context_has_sequence(ctx)) {
        tracks(ctx);
        heif_track *t = heif_context_get_track(ctx,0);
        assert(t);
        heif_context_free(ctx);
        printf("track %08x %u\n", heif_track_get_track_handler_type(t), heif_track_get_timescale(t));
        heif_decoding_options *opt = heif_decoding_options_alloc();
        opt->ignore_sequence_editlist = 1;
        int i = 0;
        for (;;) {
            heif_image *img = NULL;
            heif_error r = heif_track_decode_next_image(t,&img,heif_colorspace_undefined,heif_chroma_undefined,opt);
            if (r.code == heif_error_End_of_sequence) break;
            OK(r);
            assert(img && ++i <= 8);
            frame(img,1);
        }
        assert(i);
        heif_decoding_options_free(opt);
        heif_track_release(t);
    } else {
        heif_image_handle *h = NULL;
        OK(heif_context_get_primary_image_handle(ctx,&h));
        heif_context_free(ctx);
        printf("projection %d\n",heif_image_handle_get_omaf_image_projection(h));
        heif_image *img = NULL;
        heif_decoding_options *opts = NULL;
        if (argc >= 4) {
            opts = heif_decoding_options_alloc();
            assert(opts);
            opts->output_image_nclx_profile_passthrough = 1;
            if (argc == 5) opts->decoder_id = argv[4];
        }
        OK(heif_decode_image(h,&img,heif_colorspace_undefined,heif_chroma_undefined,opts));
        if (opts) heif_decoding_options_free(opts);
        heif_image_handle_release(h);
        frame(img,0);
    }
    heif_deinit();
    return 0;
}
