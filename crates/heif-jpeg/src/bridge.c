// SPDX-License-Identifier: LGPL-3.0-or-later
// Keep libjpeg's error handling inside C. The caller of each setjmp frame
// owns the codec struct, so its fields survive a longjmp.
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <setjmp.h>
#include <jpeglib.h>

#define STR1(x) #x
#define STR(x) STR1(x)
#ifndef LIBJPEG_TURBO_VERSION
#error "heif-jpeg requires libjpeg-turbo"
#endif
const char *heif_rs_jpeg_version(void) { return STR(LIBJPEG_TURBO_VERSION); }

struct error_state { struct jpeg_error_mgr base; jmp_buf escape; };
static void stop(j_common_ptr ctx) {
    struct error_state *s = (struct error_state *)ctx->err;
    longjmp(s->escape, 1);
}
static void message(j_common_ptr ctx, int level) {
    // Invalid/truncated data must not become a successfully padded picture.
    if (level < 0) stop(ctx);
}
static void setup(j_common_ptr ctx, struct error_state *state) {
    ctx->err = jpeg_std_error(&state->base);
    state->base.error_exit = stop;
    state->base.emit_message = message;
}

static int read_rows(j_decompress_ptr d, const uint8_t *src, unsigned long len,
                     unsigned w, unsigned h, int components, int inks, uint8_t *dst) {
    struct error_state state;
    setup((j_common_ptr)d, &state);
    if (setjmp(state.escape)) return -1;
    jpeg_create_decompress(d);
    jpeg_mem_src(d, src, len);
    if (jpeg_read_header(d, TRUE) != JPEG_HEADER_OK ||
        d->image_width != w || d->image_height != h ||
        d->data_precision != 8 || d->num_components != components) return -1;
    const int mono = components == 1;
    if (components == 4) {
        if (d->jpeg_color_space != JCS_CMYK && d->jpeg_color_space != JCS_YCCK) return -1;
        d->out_color_space = JCS_CMYK;
    } else {
        d->out_color_space = mono ? JCS_GRAYSCALE : JCS_YCbCr;
    }
    if (!jpeg_start_decompress(d) || d->output_width != w || d->output_height != h ||
        d->output_components != components) return -1;

    const size_t area = (size_t)w*h, cw = (w+1)/2, size = cw*((h+1)/2);
    JSAMPARRAY row = (*d->mem->alloc_sarray)((j_common_ptr)d, JPOOL_IMAGE,
                                              w*d->output_components, 1);
    for (unsigned y=0; y<h; y++) {
        if (jpeg_read_scanlines(d, row, 1) != 1) return -1;
        if (inks && components == 4) {
            // Retain the four independent channels for ICC processing.
            const unsigned invert = inks == 2 ? 255 : 0;
            for (unsigned x=0; x<w*4; x++) dst[(size_t)y*w*4+x] = row[0][x] ^ invert;
            continue;
        }
        if (components == 4) {
            // Adobe-inverted CMYK. Combine each component with K once,
            // rounding to nearest and storing the identity G,B,R layout.
            for (unsigned x=0; x<w; x++) {
                const uint8_t *ink = row[0] + 4*x;
                const unsigned k = ink[3];
                const size_t i = (size_t)y*w + x;
                dst[i] = (uint8_t)((ink[1]*k + 127)/255);
                dst[i + area] = (uint8_t)((ink[2]*k + 127)/255);
                dst[i + 2*area] = (uint8_t)((ink[0]*k + 127)/255);
            }
            continue;
        }
        // libheif's JPEG plugin selects the top left chroma sample of each
        // 2x2 group after libjpeg's normal scanline upsampling.
        for (unsigned x=0; x<w; x++) {
            dst[(size_t)y*w+x] = row[0][mono ? x : 3*x];
            if (!mono && ((x|y)&1) == 0) {
                size_t off = area + (y/2)*cw + x/2;
                dst[off] = row[0][3*x+1];
                dst[off+size] = row[0][3*x+2];
            }
        }
    }
    return jpeg_finish_decompress(d) ? 0 : -1;
}

int heif_rs_jpeg_read(const uint8_t *src, unsigned long len, unsigned w, unsigned h,
                      int components, int inks, uint8_t *dst) {
    struct jpeg_decompress_struct d = {0};
    int rc = read_rows(&d,src,len,w,h,components,inks,dst);
    jpeg_destroy_decompress(&d);
    return rc;
}

// A bounded destination. Grow by chunks as the encoder actually writes
// instead of reserving a worst-case frame before starting compression.
struct output {
    struct jpeg_destination_mgr mgr;
    uint8_t *data;
    size_t cap, used;
};
static void begin(j_compress_ptr c) {
    struct output *o = (struct output *)c->dest;
    o->mgr.next_output_byte = o->data;
    o->mgr.free_in_buffer = o->cap;
}
static boolean more(j_compress_ptr c) {
    struct output *o = (struct output *)c->dest;
    if (o->cap >= (256U<<20)) stop((j_common_ptr)c);
    uint8_t *next = realloc(o->data, 2*o->cap);
    if (!next) stop((j_common_ptr)c);
    o->data = next;
    o->mgr.next_output_byte = next+o->cap;
    o->mgr.free_in_buffer = o->cap;
    o->cap *= 2;
    return TRUE;
}
static void end(j_compress_ptr c) {
    struct output *o = (struct output *)c->dest;
    o->used = o->cap-o->mgr.free_in_buffer;
}

static int write_rows(j_compress_ptr c, const uint8_t *src, unsigned w, unsigned h,
                      int layout, int quality, struct output *out) {
    struct error_state state;
    setup((j_common_ptr)c, &state);
    if (setjmp(state.escape)) return -1;
    jpeg_create_compress(c);
    out->mgr.init_destination = begin;
    out->mgr.empty_output_buffer = more;
    out->mgr.term_destination = end;
    c->dest = &out->mgr;
    c->image_width = w;
    c->image_height = h;
    c->input_components = layout ? 3 : 1;
    c->in_color_space = layout ? JCS_YCbCr : JCS_GRAYSCALE;
    jpeg_set_defaults(c);
    const unsigned dx = layout == 3 ? 1 : 2, dy = layout == 1 ? 2 : 1;
    if (layout) {
        c->comp_info[0].h_samp_factor = dx;
        c->comp_info[0].v_samp_factor = dy;
    }
    jpeg_set_quality(c,quality,TRUE);
    jpeg_start_compress(c,TRUE);
    const size_t area = (size_t)w*h, cw = (w+dx-1)/dx, size = cw*((h+dy-1)/dy);
    JSAMPARRAY row = (*c->mem->alloc_sarray)((j_common_ptr)c, JPOOL_IMAGE,
                                             w*c->input_components, 1);
    for (unsigned y=0; y<h; y++) {
        for (unsigned x=0; x<w; x++) {
            row[0][layout ? 3*x : x] = src[(size_t)y*w+x];
            if (layout) {
                size_t off = area + (y/dy)*cw + x/dx;
                row[0][3*x+1] = src[off];
                row[0][3*x+2] = src[off+size];
            }
        }
        if (jpeg_write_scanlines(c,row,1) != 1) return -1;
    }
    jpeg_finish_compress(c);
    return 0;
}
uint8_t *heif_rs_jpeg_write(const uint8_t *src, unsigned w, unsigned h, int layout,
                            int quality, size_t *len) {
    struct jpeg_compress_struct c = {0};
    struct output out = {0};
    out.cap = 4096;
    out.data = malloc(out.cap);
    if (!out.data) return NULL;
    int rc = write_rows(&c,src,w,h,layout,quality,&out);
    jpeg_destroy_compress(&c);
    if (rc) {free(out.data); return NULL;}
    *len = out.used;
    return out.data;
}
void heif_rs_jpeg_free(uint8_t *data) { free(data); }
