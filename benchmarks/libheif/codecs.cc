// SPDX-License-Identifier: LGPL-3.0-or-later
// Direct codec diagnostic. This executable does not link to libheif.
// Settings follow the 8-bit still-image paths in libheif v1.23.7's
// encoder_x265.cc, encoder_aom.cc, decoder_libde265.cc and decoder_dav1d.cc.
// Upstream codec adapters copyright (c) 2017, 2020 Dirk Farin, LGPL-3.0-or-later.
#include "worker_common.h"
#include <aom/aom_encoder.h>
#include <aom/aomcx.h>
#include <dav1d/dav1d.h>
#include <libde265/de265.h>
#include <x265.h>
#include <climits>

namespace {
BenchResult encoded(const Task& task, const Bytes& output, Clock::time_point start) {
    const auto elapsed = Clock::now() - start;
    if (output.empty()) throw BenchError("empty compressed output");
    if (task.fd >= 0) emit(task.fd, output.data(), output.size());
    return {task.width, task.height, output.size(), elapsed};
}

BenchResult encode_hevc(const Task& t, Bytes& input) {
    const auto start = Clock::now();
    const auto* api = x265_api_get(8);
    if (!api || api->sizeof_param != sizeof(x265_param) ||
        api->sizeof_picture != sizeof(x265_picture)) throw BenchError("incompatible x265");
    auto p = own(api->param_alloc(), api->param_free);
    if (api->param_default_preset(p.get(), preset, "ssim") ||
        api->param_apply_profile(p.get(), "mainstillpicture")) throw BenchError("x265 preset");
    p->totalFrames = 1;
    p->internalCsp = X265_CSP_I420;
    p->internalBitDepth = 8;
    p->sourceWidth = t.width;
    p->sourceHeight = t.height;
    p->fpsNum = 1;
    p->fpsDenom = 25;
    p->logLevel = X265_LOG_NONE;
    p->rc.rfConstant = (100 - t.quality) / 2.0;
    const auto pools = t.threads == 1 ? "none" : std::to_string(t.threads - 1);
    const char* settings[][2] = {
        {"info", "0"}, {"limit-modes", "0"}, {"limit-refs", "0"}, {"ctu", "64"},
        {"rskip", "0"}, {"rect", "1"}, {"amp", "1"}, {"aq-mode", "1"},
        {"psy-rd", "1.0"}, {"psy-rdoq", "1.0"}, {"tu-intra-depth", "2"},
        {"range", "full"}, {"colorprim", "1"}, {"transfer", "13"}, {"colormatrix", "6"},
        {"frame-threads", "1"}, {"pools", pools.c_str()},
    };
    for (const auto& setting : settings) {
        if (api->param_parse(p.get(), setting[0], setting[1])) throw BenchError("x265 parameter");
    }
    auto encoder = own(api->encoder_open(p.get()), api->encoder_close);
    auto pic = own(api->picture_alloc(), api->picture_free);
    api->picture_init(p.get(), pic.get());
    auto* src = input.data();
    for (int c = 0; c < 3; ++c) {
        const int scale = c == 0 ? 1 : 2;
        pic->planes[c] = src;
        pic->stride[c] = t.width / scale;
        src += static_cast<size_t>(pic->stride[c]) * (t.height / scale);
    }

    // Normalize Annex B to the same four-byte length prefixes that the
    // libheif HEVC decoder receives, including VPS/SPS/PPS.
    Bytes output;
    x265_picture* frame = pic.get();
    int frames;
    do {
        x265_nal* nals = nullptr;
        uint32_t count = 0;
        frames = api->encoder_encode(encoder.get(), &nals, &count, frame, nullptr);
        if (frames < 0) throw BenchError("x265 encode");
        for (uint32_t i = 0; i < count; ++i) {
            const auto* data = nals[i].payload;
            uint32_t size = nals[i].sizeBytes;
            while (size && *data == 0) { ++data; --size; }
            if (size < 3 || *data != 1) throw BenchError("x265 NAL prefix");
            ++data;
            --size;
            for (int shift : {24, 16, 8, 0}) output.push_back(static_cast<uint8_t>(size >> shift));
            output.insert(output.end(), data, data + size);
        }
        if (!frame && !frames) break;
        frame = nullptr;
    } while (true);
    return encoded(t, output, start);
}

void aom_check(aom_codec_err_t error) {
    if (error != AOM_CODEC_OK) throw BenchError("libaom error " + std::to_string(error));
}

BenchResult encode_av1(const Task& t, Bytes& input) {
    const auto start = Clock::now();
    auto* iface = aom_codec_av1_cx();
    aom_codec_enc_cfg_t cfg{};
    aom_check(aom_codec_enc_config_default(iface, &cfg, AOM_USAGE_ALL_INTRA));
    cfg.g_w = t.width;
    cfg.g_h = t.height;
    cfg.g_limit = 1;
    cfg.g_lag_in_frames = 0;
    cfg.kf_mode = AOM_KF_DISABLED;
    cfg.kf_max_dist = 0;
    cfg.g_profile = 0;
    cfg.g_bit_depth = AOM_BITS_8;
    cfg.g_input_bit_depth = 8;
    cfg.rc_end_usage = AOM_Q;
    cfg.rc_min_quantizer = 0;
    cfg.rc_max_quantizer = 63;
    cfg.g_threads = t.threads;
    cfg.g_timebase = {1, 25};
    aom_codec_ctx_t codec{};
    aom_check(aom_codec_enc_init(&codec, iface, &cfg, 0));
    auto guard = own(&codec, aom_codec_destroy);
    int cq = ((100 - t.quality) * 63 + 50) / 100;
    auto tune = AOM_TUNE_SSIM;
#ifdef AOM_HAVE_TUNE_IQ
    if (aom_codec_version() >= 0x030d00) {
        if (t.quality != 80) throw BenchError("direct libaom IQ comparison requires --quality 80");
        tune = AOM_TUNE_IQ;
        cq = 15;
    }
#endif
    aom_check(aom_codec_control(&codec, AOME_SET_CPUUSED, av1_speed));
    aom_check(aom_codec_control(&codec, AOME_SET_CQ_LEVEL, cq));
    if (t.threads > 1) aom_check(aom_codec_control(&codec, AV1E_SET_ROW_MT, 1));
#ifdef AOM_CTRL_AV1E_SET_AUTO_TILES
    aom_check(aom_codec_control(&codec, AV1E_SET_AUTO_TILES, 0));
#endif
    aom_check(aom_codec_control(&codec, AV1E_SET_COLOR_RANGE, 1));
    aom_check(aom_codec_control(&codec, AV1E_SET_CHROMA_SAMPLE_POSITION, AOM_CSP_UNKNOWN));
    aom_check(aom_codec_control(&codec, AV1E_SET_COLOR_PRIMARIES, 1));
    aom_check(aom_codec_control(&codec, AV1E_SET_TRANSFER_CHARACTERISTICS, 13));
    aom_check(aom_codec_control(&codec, AV1E_SET_MATRIX_COEFFICIENTS, 6));
    aom_check(aom_codec_control(&codec, AOME_SET_TUNING, tune));
#ifdef AOM_CTRL_AV1E_SET_SKIP_POSTPROC_FILTERING
    aom_check(aom_codec_control(&codec, AV1E_SET_SKIP_POSTPROC_FILTERING, 1));
#endif
    aom_check(aom_codec_control(&codec, AV1E_SET_ENABLE_INTRABC, 1));
    auto image = own(aom_img_wrap(nullptr, AOM_IMG_FMT_I420, t.width, t.height, 1, input.data()),
                     aom_img_free);
    Bytes output;
    for (int pass = 0; pass < 2; ++pass) {
        aom_check(aom_codec_encode(&codec, pass ? nullptr : image.get(), -pass, 1 - pass, 0));
        aom_codec_iter_t it = nullptr;
        while (const auto* pkt = aom_codec_get_cx_data(&codec, &it)) {
            if (pkt->kind == AOM_CODEC_CX_FRAME_PKT) {
                auto* data = static_cast<const uint8_t*>(pkt->data.frame.buf);
                output.insert(output.end(), data, data + pkt->data.frame.sz);
            }
        }
    }
    return encoded(t, output, start);
}

void plane(const Task& t, int c, const uint8_t* data, ptrdiff_t stride) {
    const int scale = c ? 2 : 1;
    const int w = t.width / scale, h = t.height / scale;
    if (!data || stride < w) throw BenchError("invalid native plane");
    if (t.fd >= 0) {
        for (int y = 0; y < h; ++y) emit(t.fd, data + y * stride, w);
    }
}

void de265_check(de265_error status) {
    if (status != DE265_OK) throw BenchError("libde265 error " + std::to_string(status));
}

BenchResult decode_hevc(const Task& t, const Bytes& input) {
    // heif_init initializes the built-in libde265 plugin before the timer.
    de265_check(de265_init());
    struct Shutdown { ~Shutdown() { de265_free(); } } shutdown;
    const auto start = Clock::now();
    auto decoder = own(de265_new_decoder(), de265_free_decoder);
    de265_check(de265_start_worker_threads(decoder.get(), t.threads));
    size_t pos = 0;
    while (pos < input.size()) {
        if (input.size() - pos < 4) throw BenchError("truncated NAL prefix");
        uint32_t length = 0;
        for (int i = 0; i < 4; ++i) length = length * 256 + input[pos++];
        if (length < 2 || length > INT_MAX || length > input.size() - pos) throw BenchError("NAL length");
        de265_check(de265_push_NAL(decoder.get(), input.data() + pos, length, 0, nullptr));
        pos += length;
    }
    de265_check(de265_flush_data(decoder.get()));
    int more;
    do {
        more = 0;
        de265_check(de265_decode(decoder.get(), &more));
        if (const auto* img = de265_get_next_picture(decoder.get())) {
            const auto elapsed = Clock::now() - start;
            if (de265_get_chroma_format(img) != de265_chroma_420) throw BenchError("expected HEVC 4:2:0");
            for (int c = 0; c < 3; ++c) {
                const int scale = c ? 2 : 1;
                if (de265_get_image_width(img, c) != t.width / scale ||
                    de265_get_image_height(img, c) != t.height / scale ||
                    de265_get_bits_per_pixel(img, c) != 8) throw BenchError("unexpected HEVC layout");
                int stride = 0;
                auto* data = de265_get_image_plane(img, c, &stride);
                plane(t, c, data, stride);
            }
            de265_release_next_picture(decoder.get());
            return {t.width, t.height, t.i420_size(), elapsed};
        }
    } while (more);
    throw BenchError("missing HEVC picture");
}

BenchResult decode_av1(const Task& t, const Bytes& input) {
    const auto start = Clock::now();
    Dav1dSettings settings;
    dav1d_default_settings(&settings);
    settings.all_layers = 0;
    settings.n_threads = t.threads;
    settings.frame_size_limit = static_cast<unsigned>(t.width) * t.height;
    Dav1dContext* ctx = nullptr;
    if (dav1d_open(&ctx, &settings)) throw BenchError("dav1d open");
    auto decoder = own(ctx, [](Dav1dContext* p) { dav1d_close(&p); });
    Dav1dData packet{};
    auto packet_guard = own(&packet, dav1d_data_unref);
    // The input remains alive through decoder close.
    if (dav1d_data_wrap(&packet, input.data(), input.size(), [](const uint8_t*, void*) {}, nullptr) ||
        dav1d_send_data(ctx, &packet)) throw BenchError("dav1d input");
    Dav1dPicture pic{};
    int status = dav1d_get_picture(ctx, &pic);
    // With frame threading the only picture can still be buffered at EOF.
    if (status == DAV1D_ERR(EAGAIN)) status = dav1d_get_picture(ctx, &pic);
    if (status) throw BenchError("dav1d picture");
    const auto elapsed = Clock::now() - start;
    auto pic_guard = own(&pic, dav1d_picture_unref);
    if (pic.p.w != t.width || pic.p.h != t.height || pic.p.layout != DAV1D_PIXEL_LAYOUT_I420 ||
        pic.p.bpc != 8) throw BenchError("unexpected AV1 layout");
    for (int c = 0; c < 3; ++c) plane(t, c, static_cast<const uint8_t*>(pic.data[c]), pic.stride[c != 0]);
    return {t.width, t.height, t.i420_size(), elapsed};
}

BenchResult run(const Task& task) {
    if (task.mode != "direct") throw BenchError("expected direct mode");
    auto input = read_input();
    if (task.encoding()) {
        if (input.size() != task.i420_size()) throw BenchError("incorrect I420 buffer size");
        return task.hevc() ? encode_hevc(task, input) : encode_av1(task, input);
    }
    return task.hevc() ? decode_hevc(task, input) : decode_av1(task, input);
}
} // namespace

int main(int argc, char** argv) {
    return launch(argc, argv, run);
}
