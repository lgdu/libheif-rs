// SPDX-License-Identifier: LGPL-3.0-or-later
// x265 reconstruction is a fourth, independent pixel reference. Compare
// NAL units first so that a parameter or padding change cannot go unnoticed.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <assert.h>
#include <x265.h>
int main(int argc, char **argv) {
    assert(argc == 5);
    int w = atoi(argv[1]), h = atoi(argv[2]), depth = atoi(argv[3]), q = atoi(argv[4]);
    assert((w == 5 && h == 3) || (w == 129 && h == 97));
    assert((depth == 8 || depth == 10 || depth == 12) && q >= 0 && q <= 100);
    int pw = w < 64 ? 64 : w + 1, ph = h < 64 ? 64 : h + 1, step = depth > 8 ? 2 : 1;
    const x265_api *api = x265_api_get(depth);
    assert(api && api->sizeof_param == sizeof(x265_param) && api->sizeof_picture == sizeof(x265_picture));
    x265_param *p = api->param_alloc();
    assert(p && !api->param_default_preset(p, "medium", "ssim"));
    assert(!api->param_apply_profile(p, depth == 12   ? "main12-intra"
                                        : depth == 10 ? "main10-intra"
                                                      : "mainstillpicture"));
    p->sourceWidth = pw;
    p->sourceHeight = ph;
    p->internalCsp = X265_CSP_I444;
    p->internalBitDepth = depth;
    p->totalFrames = 1;
    p->fpsNum = 1;
    p->fpsDenom = 25;
    p->logLevel = X265_LOG_NONE;
    p->rc.rfConstant = (100 - q) / 2.0;
    const char *cfg[][2] = {{"info", "0"},
                            {"limit-modes", "0"},
                            {"limit-refs", "0"},
                            {"ctu", w < 64 ? "16" : "64"},
                            {"rskip", "0"},
                            {"rect", "1"},
                            {"amp", "1"},
                            {"aq-mode", "1"},
                            {"psy-rd", "1.0"},
                            {"psy-rdoq", "1.0"},
                            {"range", "full"},
                            {"colorprim", "1"},
                            {"transfer", "13"},
                            {"colormatrix", "6"},
                            {"tu-intra-depth", "2"},
                            {"frame-threads", "1"},
                            {"pools", "none"}};
    for (size_t i = 0; i < sizeof cfg / sizeof cfg[0]; ++i)
        assert(!api->param_parse(p, cfg[i][0], cfg[i][1]));
    x265_encoder *encoder = api->encoder_open(p);
    x265_picture *in = api->picture_alloc(), *out = api->picture_alloc();
    assert(encoder && in && out);
    api->picture_init(p, in);
    api->picture_init(p, out);
    in->bitDepth = depth;
    FILE *raw = fopen("q.yuv", "rb");
    assert(raw);
    for (int k = 0; k < 3; ++k) {
        int stride = pw * step;
        uint8_t *plane = malloc((size_t)stride * ph);
        assert(plane);
        in->planes[k] = plane;
        in->stride[k] = stride;
        for (int y = 0; y < ph; ++y) {
            uint8_t *row = plane + y * stride;
            if (y >= h) {
                memcpy(row, row - stride, stride);
                continue;
            }
            assert(fread(row, step, w, raw) == (size_t)w);
            for (int x = w; x < pw; ++x)
                memcpy(row + x * step, row + (w - 1) * step, step);
        }
    }
    assert(fgetc(raw) == EOF && !fclose(raw));
    x265_nal *nals = NULL;
    uint32_t count = 0;
#if X265_BUILD == 212
    x265_picture *dst[MAX_LAYERS] = {out};
#else
    x265_picture *dst = out;
#endif
    int ret = api->encoder_encode(encoder, &nals, &count, in, dst);
    if (!ret)
        ret = api->encoder_encode(encoder, &nals, &count, NULL, dst);
    assert(ret == 1 && count && out->bitDepth == depth);
    FILE *file = fopen("x265.h265", "wb");
    assert(file);
    for (uint32_t i = 0; i < count; ++i) {
        const uint8_t *nal = nals[i].payload;
        size_t bytes = nals[i].sizeBytes;
        while (bytes && !*nal) {
            ++nal;
            --bytes;
        }
        assert(bytes >= 4 && *nal == 1);
        if (nal[1] == 0x4e && nal[3] == 5)
            continue;
        assert(fwrite("\0\0\0", 1, 3, file) == 3 && fwrite(nal, 1, bytes, file) == bytes);
    }
    assert(!fclose(file));
    file = fopen("x265.yuv", "wb");
    assert(file);
    for (int k = 0; k < 3; ++k) {
        assert(out->planes[k] && out->stride[k] >= step * w);
        for (int y = 0; y < h; ++y)
            assert(fwrite((uint8_t *)out->planes[k] + y * out->stride[k], step, w, file) == (size_t)w);
    }
    assert(!fclose(file));
    printf("%s\n", api->version_str);
    api->encoder_close(encoder);
    for (int k = 0; k < 3; ++k)
        free(in->planes[k]);
    api->picture_free(in);
    api->picture_free(out);
    api->param_free(p);
}
