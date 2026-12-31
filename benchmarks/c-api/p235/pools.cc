// SPDX-License-Identifier: LGPL-3.0-or-later
// Run in a new process for each registration order. The two ID variants
// forward to the original decoder factories and own no decoded images.
#include <libheif/heif.h>
#include <libheif/heif_plugin.h>
#include <libheif/heif_sequences.h>
#include "plugins/decoder_libde265.h"
#include "plugins/decoder_dav1d.h"
#include <libde265/de265.h>
#include <dav1d/dav1d.h>
#include <algorithm>
#include <cassert>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dirent.h>
#include <string>
#include <thread>
#include <vector>

static int tasks() {
    auto *dir = opendir("/proc/self/task");
    assert(dir);
    int n = 0;
    while (auto *e = readdir(dir))
        n += e->d_name[0] != '.';
    closedir(dir);
    return n;
}
static int peak = 0, opened = 0, closed = 0, native[2] = {}, requested = 0, with_limits = 0;
static std::string factories;
extern "C" {
de265_error __real_de265_start_worker_threads(de265_decoder_context *, int);
de265_error __wrap_de265_start_worker_threads(de265_decoder_context *c, int n) {
    assert(n == requested);
    ++native[0];
    auto result = __real_de265_start_worker_threads(c, n);
    peak = std::max(peak, tasks());
    return result;
}
int __real_dav1d_open(Dav1dContext **c, const Dav1dSettings *s);
int __wrap_dav1d_open(Dav1dContext **c, const Dav1dSettings *s) {
    assert(s->n_threads == requested);
    ++native[1];
    int result = __real_dav1d_open(c, s);
    peak = std::max(peak, tasks());
    return result;
}
}
static const heif_decoder_plugin *base[2];
static heif_decoder_plugin tables[2][2];
static const char *const ids[] = {"p235-v5", "p235-v6"};
template <int codec> static int score(heif_compression_format f) {
    return f == (codec ? heif_compression_AV1 : heif_compression_HEVC) ? 900 : 0;
}
template <int codec> static int rank(const heif_decoder_plugin_compressed_format_description *desc) {
    return score<codec>(desc->format);
}
template <int api> static heif_error create(void **out, const heif_decoder_plugin_options *input) {
    int id = input->format == heif_compression_AV1;
    heif_decoder_plugin_options settings{};
    settings.format = input->format;
    settings.num_threads = input->num_threads;
    settings.strict_decoding = input->strict_decoding;
    if (api == 6) {
        settings.limits = input->limits;
        with_limits += settings.limits != nullptr;
    }
    assert(input->num_threads == requested);
    auto e = base[id]->new_decoder2(out, &settings);
    if (!e.code) {
        ++opened;
        factories += char('0' + api);
        factories += id ? 'A' : 'H';
    }
    return e;
}
template <int codec> static void release(void *ctx) {
    base[codec]->free_decoder(ctx);
    ++closed;
}
template <int codec> static void prepare(int api) {
    auto &p = tables[api - 5][codec];
    p = *base[codec];
    p.id_name = ids[api - 5];
    p.plugin_api_version = api;
    p.does_support_format = score<codec>;
    p.does_support_format2 = rank<codec>;
    p.new_decoder2 = api == 5 ? create<5> : create<6>;
    p.free_decoder = release<codec>;
    assert(!heif_register_decoder_plugin(&p).code);
}
static bool exact(const heif_image *im, int frame) {
    for (auto c : {heif_channel_Y, heif_channel_Cb, heif_channel_Cr, heif_channel_Alpha}) {
        int n = c == heif_channel_Cb || c == heif_channel_Cr ? 32 : 64;
        int base = c == heif_channel_Cb ? 4096 : c == heif_channel_Cr ? 5120 : 0;
        size_t stride = 0;
        const uint8_t *data = heif_image_get_plane_readonly2(im, c, &stride);
        if (!data || stride < size_t(n) || heif_image_get_width(im, c) != n ||
            heif_image_get_height(im, c) != n)
            return false;
        for (int y = 0; y < n; y++)
            for (int x = 0; x < n; x++) {
                int j = base + n * y + x;
                if (data[y * stride + x] !=
                    uint8_t((j % 64) * 13 + (j / 64) * 37 + (frame % 2 ? 6 : 1) * 29 + j / 19))
                    return false;
            }
    }
    return heif_image_get_duration(im) == unsigned(37 + frame);
}
int main(int argc, char **argv) {
    assert(argc == 6);
    int reverse = atoi(argv[1]), which = atoi(argv[2]), until = atoi(argv[4]);
    requested = atoi(argv[5]);
    assert(!heif_init(nullptr).code);
    int initial = tasks();
    base[0] = get_decoder_plugin_libde265();
    base[1] = get_decoder_plugin_dav1d();
    assert(base[0]->plugin_api_version == 5 && base[1]->plugin_api_version == 6);
    for (int i = 0; i < 2; i++) {
        int api = 5 + (i ^ reverse);
        prepare<0>(api);
        prepare<1>(api);
    }
    int lead = -1;
    for (auto codec : {heif_compression_AV1, heif_compression_HEVC}) {
        const heif_decoder_descriptor *descs[2];
        assert(heif_get_decoder_descriptors(codec, descs, 2) == 2);
        const char *first = heif_decoder_descriptor_get_id_name(descs[0]);
        int n = !strcmp(first, ids[1]);
        assert(!strcmp(first, ids[n]) && !strcmp(heif_decoder_descriptor_get_id_name(descs[1]), ids[!n]));
        if (lead != -1)
            assert(lead == n);
        lead = n;
    }
    auto *ctx = heif_context_alloc();
    auto rc = heif_context_read_from_file(ctx, argv[3], nullptr);
    auto *t = !rc.code ? heif_context_get_track(ctx, 0) : nullptr;
    auto *opts = heif_decoding_options_alloc();
    opts->num_codec_threads = requested;
    opts->decoder_id = which ? ids[which - 5] : nullptr;
    int total = 0, match = 0;
    std::vector<heif_image *> keep;
    std::string read = std::to_string(rc.code) + "/" + std::to_string(rc.subcode);
    if (t) {
        while (total < until) {
            heif_image *im = nullptr;
            rc = heif_track_decode_next_image(t, &im, heif_colorspace_undefined, heif_chroma_undefined,
                                              opts);
            if (rc.code) {
                assert(!im);
                break;
            }
            assert(im);
            keep.push_back(im);
            total++;
        }
    }
    heif_decoding_options_free(opts);
    int pending = opened - closed;
    // Release from another thread. The returned planes must survive every backend.
    std::thread close([&] {
        heif_context_free(ctx);
        if (t)
            heif_track_release(t);
    });
    close.join();
    int before_deinit = closed;
    heif_deinit();
    for (int i = 0; i < total; i++) {
        match += exact(keep[i], i);
        heif_image_release(keep[i]);
    }
    // A joined thread can remain listed in procfs until its final kernel
    // cleanup. Check that the process returns to its original task count.
    auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(3);
    while (tasks() > initial && std::chrono::steady_clock::now() < deadline)
        std::this_thread::yield();
    printf("%d,%s,%d/%d,%d,%d,%s,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d\n", 5 + lead, read.c_str(), rc.code,
           rc.subcode, total, match, factories.c_str(), opened, pending, before_deinit, closed, native[0],
           native[1], with_limits, initial, peak, tasks());
}
