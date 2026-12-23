// SPDX-License-Identifier: LGPL-3.0-or-later
// Link this tiny program with the same heap wrapping flags as libheif-heap.
#include "meter.h"

#include <cassert>
#include <cstdlib>
#include <initializer_list>
#include <new>

// Exercise the hooks directly to force address reuse without depending on a
// particular malloc implementation or its thread cache.
namespace meter {
void* record(void*, size_t) noexcept;
void release(void*) noexcept;
}

static void decoded_planes() {
    meter::start_output();
    auto* y = static_cast<uint8_t*>(std::malloc(240));
    auto* scratch = std::malloc(100);
    assert(y && scratch);
    std::free(scratch);
    auto* uv = static_cast<uint8_t*>(std::malloc(112));
    assert(uv);
    meter::stop();

    // A cropped Y view and two disjoint chroma views sharing one allocation.
    // Only visible samples count. Before chroma was allocated, the temporary
    // buffer made the working set 240 - 160 + 100 = 180 (later just 128).
    meter::mark_output(uv + 64, 16, 2, 24);
    meter::mark_output(y + 16, 40, 4, 56);
    meter::mark_output(uv + 8, 16, 2, 24);
    const auto stats = meter::stats();
    const auto output = meter::output_stats();
    assert(!stats.invalid && stats.allocations == 3 && stats.peak_bytes == 352);
    assert(output.excluded_output_bytes == 224 && output.working_peak_bytes == 180);
    std::free(y);
    std::free(uv);
}

static void encoded_copy() {
    meter::start_output();
    auto* writer = std::malloc(256);
    auto* copy = std::malloc(160);
    assert(writer && copy);
    meter::mark_output(copy, 150);
    std::free(copy);
    meter::stop();
    const auto output = meter::output_stats();
    assert(!meter::stats().invalid && meter::stats().peak_bytes == 416);
    assert(output.excluded_output_bytes == 150 && output.working_peak_bytes == 266);
    std::free(writer);
}

static void reused_address() {
    uint8_t storage[512];
    // The same address hosts scratch, output, then scratch again. Either
    // scratch generation can set the peak, independently of the output.
    for (size_t before : {size_t(300), size_t(400)}) {
        meter::start_output();
        meter::record(storage, before);
        meter::release(storage);
        meter::record(storage, 512);
        meter::mark_output(storage, 256);
        meter::release(storage);
        meter::record(storage, 350);
        meter::release(storage);
        meter::stop();
        const auto output = meter::output_stats();
        assert(!meter::stats().invalid && meter::stats().peak_bytes == 512);
        assert(output.excluded_output_bytes == 256);
        assert(output.working_peak_bytes == (before == 300 ? 350 : 400));
    }
}

static void invalid_marks() {
    uint8_t storage[128];
    for (int i = 0; i < 4; ++i) {
        meter::start_output();
        meter::record(storage, 128);
        if (i == 0) meter::mark_output(storage + 32, 32, 3, 40); // last row out of bounds
        if (i == 1) meter::mark_output(storage, 8, SIZE_MAX, 8);
        if (i == 2) {
            meter::mark_output(storage, 64);
            meter::mark_output(storage + 32, 64); // overlapping outputs
        }
        meter::release(storage);
        if (i == 3) meter::mark_output(storage, 64); // no live owner
        meter::stop();
        assert(meter::stats().invalid);
    }
}

int main() {
    void* input = std::malloc(1024 * 1024);
    assert(input);
    meter::start();
    auto* a = std::malloc(100);
    auto* b = std::calloc(2, 31);
    assert(a && b);
    std::free(input);
    std::free(a);
    auto* c = ::operator new[](70, std::nothrow);
    assert(c);
    std::free(b);
    auto* d = ::operator new(111);
    ::operator delete[](c);
    ::operator delete(d);
    // 100 + 62, then 62 + 70, then 70 + 111. Monitor allocations
    // and input must not count. A cumulative counter would report 343.
    meter::stop();
    const auto heap = meter::stats();
    assert(!heap.invalid && heap.allocations == 4 && heap.peak_bytes == 181);

    decoded_planes();
    encoded_copy();
    reused_address();
    invalid_marks();

    meter::start_output();
    const auto start = meter::Clock::now();
    // Colour and auxiliary alpha use consecutive codec passes. Each outer
    // native call contributes once, even if it nests another wrapped call.
    for (int pass = 0; pass < 2; ++pass) {
        meter::invoke([] {
            meter::invoke([] {
                const auto end = meter::Clock::now() + std::chrono::milliseconds(1);
                while (meter::Clock::now() < end) {}
            });
        });
    }
    const auto ns = std::chrono::duration_cast<std::chrono::nanoseconds>(
        meter::Clock::now() - start).count();
    meter::stop();
    meter::mark_output(&start, sizeof(start)); // no heap tracking in the time build
    const auto output = meter::output_stats();
    assert(!output.excluded_output_bytes && !output.working_peak_bytes);
    const auto timing = meter::stats();
    assert(!timing.invalid && timing.calls == 2 && timing.peak_bytes == 0);
    assert(timing.native_ns >= 2000000 && timing.native_ns <= static_cast<uint64_t>(ns));
}
