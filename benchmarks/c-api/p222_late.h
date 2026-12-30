// SPDX-License-Identifier: LGPL-3.0-or-later
// Part of p217_async.cc. Keep reader objects and their backing bytes alive
// until the last decode completes, even after the wrapper context is gone.
struct Decoded {
    int code, sub;
    std::string hash;
};

Decoded output(heif::ImageHandle h) {
    try {
        auto image = h.decode_image(heif_colorspace_RGB, heif_chroma_interleaved_RGBA);
        return {0, 0, pixels(image)};
    } catch (const heif::Error &e) {
        if (e.get_message().empty()) throw std::runtime_error("missing decode error");
        return {e.get_code(), e.get_subcode(), "-"};
    }
}

void late_reader(int i, const Bytes &data, const Bytes &replacement, const std::string &mode) {
    Source src(data, "ok", false), other(replacement, "ok", false);
    auto retained = [&]() {
        heif::Context context;
        context.read_from_reader(src);
        auto h = context.get_primary_image_handle();
        if (mode == "rebind") {
            // Synchronize ownership transfer. No simultaneous operations
            // on a mutable external context are required or assumed.
            std::async(std::launch::async, [&] {
                context.read_from_reader(other);
            }).get();
        }
        return h;
    }();
    src.mode = mode;
    // The initial scan can stop precisely at the first payload. Move
    // away in this case so a seek is required by either implementation.
    if (mode == "seek") src.pos = 0;
    const unsigned before = src.callbacks;
    const bool pause = mode == "pause";
    src.paused = pause;
    auto notice = src.waiting.get_future();
    auto pending = std::async(std::launch::async, [retained] { return output(retained); });
    bool blocked = false, parallel = false;
    if (pause) {
        blocked = notice.wait_for(10s) == std::future_status::ready
            && pending.wait_for(0s) == std::future_status::timeout;
        // Some implementations serialize reads across contexts. Never
        // require an independent read to finish before releasing the gate.
        std::promise<void> started;
        auto notice2 = started.get_future();
        auto independent = std::async(std::launch::async, [&] {
            started.set_value();
            heif::Context context;
            context.read_from_reader(other);
            return output(context.get_primary_image_handle());
        });
        notice2.wait();
        parallel = independent.wait_for(2s) == std::future_status::ready;
        src.available.set_value();
        if (independent.get().code) throw std::runtime_error("independent decode failed");
        if (!blocked) throw std::runtime_error("late reader was not parked");
    }
    auto first = pending.get();
    auto callbacks = src.callbacks - before;
    src.mode = "ok";
    auto retry = output(retained);
    if (src.callbacks > 65536 || other.callbacks > 65536)
        throw std::runtime_error("excessive reader calls");
    std::cout << "late," << i << "," << mode << "," << int(callbacks > 0) << ","
              << int(src.injected > 0) << "," << int(blocked) << "," << int(parallel) << ","
              << first.code << "/" << first.sub << "," << first.hash << ","
              << retry.code << "/" << retry.sub << "," << retry.hash << std::endl;
}

int delayed_inputs(const Bytes &a, const Bytes &b) {
    for (int i : {0, 1})
        for (auto mode : {"ok", "pause", "read", "partial", "seek", "timeout", "eof", "rebind"})
            late_reader(i, i ? b : a, i ? a : b, mode);
    return 0;
}
