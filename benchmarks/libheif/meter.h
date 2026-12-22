// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once

#include <chrono>
#include <cstdint>

namespace meter {
using Clock = std::chrono::steady_clock;
struct Stats {
    uint64_t native_ns = 0;
    uint64_t caller_ns = 0;
    uint64_t peak_bytes = 0;
    uint64_t allocations = 0;
    uint64_t calls = 0;
    bool invalid = false;
};

void start();
void stop();
Stats stats();
void begin_native();
void end_native();
void add_caller(Clock::duration);

struct Native {
    Native() { begin_native(); }
    ~Native() { end_native(); }
};

struct Caller {
    Clock::time_point begin = Clock::now();
    ~Caller() { add_caller(Clock::now() - begin); }
};

template<typename F>
decltype(auto) invoke(F&& fn) {
    Native scope;
    return fn();
}
} // namespace meter

// Applied to calls in the four pinned plugin translation units only.
#define HEIF_BENCH_NATIVE(fn, ...) \
    ::meter::invoke([&]() -> decltype(auto) { return fn(__VA_ARGS__); })
