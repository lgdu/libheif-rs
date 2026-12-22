// SPDX-License-Identifier: LGPL-3.0-or-later
// Link this tiny program with the same heap wrapping flags as libheif-heap.
#include "meter.h"

#include <cassert>
#include <cstdlib>
#include <new>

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

    meter::start();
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
    const auto timing = meter::stats();
    assert(!timing.invalid && timing.calls == 2 && timing.peak_bytes == 0);
    assert(timing.native_ns >= 2000000 && timing.native_ns <= static_cast<uint64_t>(ns));
}
