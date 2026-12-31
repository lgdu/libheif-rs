// SPDX-License-Identifier: LGPL-3.0-or-later
// One translation unit compiled with upstream's C++ wrapper. Park one
// callback while another decoder advances and the UI drops its references.
#include <libheif/heif_cxx.h>
#include <atomic>
#include <chrono>
#include <future>
#include <iostream>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace {
using namespace std::chrono_literals;
using Handle = heif::ImageHandle;
void check(bool condition, const char *s) {
    if (!condition) {
        std::cerr << s << '\n';
        std::abort();
    }
}
void ok(heif_error e) {
    if (e.code) {
        std::cerr << int(e.code) << "/" << int(e.subcode) << " ";
        check(false, e.message);
    }
}

struct Document {
    std::unique_ptr<heif_context, decltype(&heif_context_free)> ctx{heif_context_alloc(),
                                                                    heif_context_free};
    Handle color, alpha;
    Document(const char *file, int workers) {
        heif_context_set_max_decoding_threads(ctx.get(), workers);
        ok(heif_context_read_from_file(ctx.get(), file, nullptr));
        heif_image_handle *h = nullptr, *a = nullptr;
        ok(heif_context_get_primary_image_handle(ctx.get(), &h));
        color = Handle(h);
        check(color.has_alpha_channel(), "missing alpha");
        ok(heif_image_handle_get_auxiliary_image_handle(h, 2, &a));
        alpha = Handle(a);
    }
    Handle select(bool mask) const { return mask ? alpha : color; }
};

struct Callbacks {
    explicit Callbacks(int point = 0) : point(point) {}
    const int point;
    std::promise<void> parked, go;
    std::atomic<int> polls{0};
    std::mutex lock;
    std::string events;
    static Callbacks &get(void *p) {
        check(p != nullptr, "progress user");
        return *static_cast<Callbacks *>(p);
    }
    void record(heif_progress_step step, char c) {
        check(step == heif_progress_step_total, "progress step");
        std::lock_guard<std::mutex> guard(lock);
        events += c;
    }
    static void begin(heif_progress_step step, int total, void *p) {
        check(total == 4, "tile count");
        get(p).record(step, 'B');
    }
    static void advance(heif_progress_step step, int n, void *p) {
        check(n >= 0 && n <= 4, "tile ordinal");
        get(p).record(step, char('0' + n));
    }
    static void end(heif_progress_step step, void *p) { get(p).record(step, 'E'); }
    static int cancel(void *p) {
        auto &g = get(p);
        if (++g.polls != g.point)
            return 0;
        g.parked.set_value();
        check(g.go.get_future().wait_for(25s) == std::future_status::ready, "did not resume");
        return 1;
    }
};

uint64_t hash(const heif::Image &image, bool mask) {
    uint64_t value = 14695981039346656037ULL;
    for (auto c : {heif_channel_Y, heif_channel_Alpha}) {
        if (mask && c == heif_channel_Alpha)
            break;
        check(image.has_channel(c) && image.get_width(c) == 126 && image.get_height(c) == 116, "plane");
        size_t stride = 0;
        const auto *data = image.get_plane2(c, &stride);
        check(data && stride >= 126, "stride");
        for (int y = 0; y < 116; y++)
            for (int x = 0; x < 126; x++) {
                value = (value ^ data[stride * y + x]) * 1099511628211ULL;
            }
    }
    return value;
}

struct Call {
    std::string status;
    uint64_t digest;
};

Call decode(Handle &h, bool mask, Callbacks &callbacks) {
    std::unique_ptr<heif_decoding_options, decltype(&heif_decoding_options_free)> opts(
        heif_decoding_options_alloc(), heif_decoding_options_free);
    opts->num_codec_threads = 1;
    opts->start_progress = Callbacks::begin;
    opts->on_progress = Callbacks::advance;
    opts->end_progress = Callbacks::end;
    opts->cancel_decoding = Callbacks::cancel;
    opts->progress_user_data = &callbacks;
    heif_image *image = nullptr;
    auto e = heif_decode_image(h.get_raw_image_handle(), &image, heif_colorspace_monochrome,
                               heif_chroma_monochrome, opts.get());
    check((image == nullptr) == (e.code != 0), "failed call returned storage");
    return {std::to_string(int(e.code)) + "/" + std::to_string(int(e.subcode)),
            image ? hash(heif::Image(image), mask) : 0};
}

void run(const char *file, const char *other, int codec, int workers, bool mask, bool shared, int point) {
    auto owner = std::make_unique<Document>(file, workers);
    auto peer = shared ? nullptr : std::make_unique<Document>(other, workers);
    auto ref = owner->select(mask).decode_image(heif_colorspace_monochrome, heif_chroma_monochrome);
    auto peer_ref = (shared ? owner : peer)
                        ->select(!mask)
                        .decode_image(heif_colorspace_monochrome, heif_chroma_monochrome);
    Callbacks gate(point), ordinary, after;
    auto request =
        std::async(std::launch::async, [selected = owner->select(mask), mask, &gate, &after]() mutable {
            // Destroy the final C++ reference inside the worker, even if
            // the async result remains with the caller.
            Handle last;
            std::swap(selected, last);
            auto canceled = decode(last, mask, gate);
            auto retry = decode(last, mask, after);
            return std::make_pair(canceled, retry);
        });
    check(gate.parked.get_future().wait_for(20s) == std::future_status::ready, "missing poll");
    auto independent = std::async(
        std::launch::async, [selected = (shared ? owner : peer)->select(!mask), mask, &ordinary]() mutable {
            Handle last;
            std::swap(selected, last);
            return decode(last, !mask, ordinary);
        });
    // A different context has no overlapping image locks. If two calls
    // meet at the same Alpha item, upstream holds m_decode_mutex through
    // cancel_decoding. Always release the barrier before joining either.
    std::thread release([&]() {
        owner.reset();
        peer.reset();
    });
    release.join();
    const bool contention = shared && (mask || point > 4);
    bool ready = independent.wait_for(contention ? 750ms : 15s) == std::future_status::ready;
    gate.go.set_value();
    check(ready || contention, "independent peer stalled");
    auto sibling = independent.get();
    auto [failed, retry] = request.get();
    check(sibling.digest == hash(peer_ref, !mask) && retry.digest == hash(ref, mask), "output changed");
    std::cout << codec << "," << workers << "," << mask << "," << shared << "," << point << "," << ready
              << "," << failed.status << "," << failed.digest << "," << gate.polls << "," << gate.events
              << "," << sibling.status << "," << sibling.digest << "," << ordinary.polls << ","
              << ordinary.events << "," << retry.status << "," << retry.digest << "," << after.polls << ","
              << after.events << std::endl;
}
} // namespace
int main(int argc, char **argv) {
    check(argc == 3, "arguments");
    ok(heif_init(nullptr));
    for (int i : {0, 1})
        for (int workers : {0, 3})
            for (bool mask : {false, true})
                for (bool shared : {false, true})
                    for (int point : {1, 4, 5, 8})
                        if (!mask || point <= 4)
                            run(argv[1 + i], argv[2 - i], i, workers, mask, shared, point);
    heif_deinit();
}
