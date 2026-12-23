// SPDX-License-Identifier: LGPL-3.0-or-later
// This support library is linked separately. Its own allocations, those of the
// driver and those inside the codec DSOs never pass through the heap counters.
#include "meter.h"
#include <algorithm>
#include <array>
#include <cstdlib>
#include <limits>
#include <mutex>
#include <new>
#include <unordered_map>
#include <vector>

namespace meter {
namespace {
Stats counters;
bool active = false;
Clock::time_point native_start;
unsigned depth = 0;
std::mutex mutex;
struct Allocation {
    size_t bytes, birth;
};
struct Output {
    size_t birth, end; // Half-open range of allocation samples, not addresses.
    size_t offset, span, payload;
};
std::unordered_map<void*, Allocation> sizes;
uint64_t live = 0;
bool track_output = false;
std::vector<uint64_t> samples;
std::array<Output, 4> outputs; // Y, Cb, Cr, Alpha at most.
size_t output_count = 0;

uint64_t ns(Clock::duration delta) {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(delta).count();
}
} // namespace

void start() {
    counters = {};
    sizes.clear();
    samples.clear();
    output_count = 0;
    track_output = false;
    live = 0;
    depth = 0;
    active = true;
}

void start_output() {
    start();
    track_output = true;
}

void stop() {
    if (depth) counters.invalid = true;
    active = false;
}

Stats stats() { return counters; }

void mark_output(const void* first, size_t row_bytes, size_t rows, size_t stride) {
    // The timing build has no wrapped allocations. Neither search nor record
    // any history there. The heap build validates the total against the result.
    if (!track_output || !counters.allocations) return;
    std::lock_guard<std::mutex> lock(mutex);
    const auto address = reinterpret_cast<uintptr_t>(first);
    for (const auto& [ptr, allocation] : sizes) {
        const auto base = reinterpret_cast<uintptr_t>(ptr);
        if (address < base || address - base >= allocation.bytes) continue;
        const size_t offset = address - base;
        const size_t available = allocation.bytes - offset;
        if (!row_bytes || !rows || row_bytes > available || output_count == outputs.size() ||
            (rows > 1 && (stride < row_bytes || rows - 1 > (available - row_bytes) / stride))) {
            break;
        }
        const size_t span = (rows - 1) * stride + row_bytes;
        for (size_t i = 0; i < output_count; ++i) {
            const auto& prev = outputs[i];
            if (prev.birth == allocation.birth && prev.offset < offset + span &&
                offset < prev.offset + prev.span) {
                counters.invalid = true;
                return;
            }
        }
        outputs[output_count++] = {allocation.birth, std::numeric_limits<size_t>::max(),
                                   offset, span, rows * row_bytes};
        return;
    }
    counters.invalid = true; // Untracked storage or an invalid visible extent.
}

OutputStats output_stats() {
    OutputStats out;
    if (!track_output || !counters.allocations) return out;
    for (size_t i = 0; i < output_count; ++i) {
        out.excluded_output_bytes += outputs[i].payload;
    }
    // Freeing storage cannot increase the working set. Replay only the live
    // byte count just after each allocation, subtracting payload precisely
    // during its owning allocation's lifetime (including before it was marked).
    for (size_t i = 0; i < samples.size(); ++i) {
        auto working = samples[i];
        for (size_t j = 0; j < output_count; ++j) {
            const auto& output = outputs[j];
            if (output.birth <= i && i < output.end) working -= output.payload;
        }
        out.working_peak_bytes = std::max(out.working_peak_bytes, working);
    }
    return out;
}

// Only single-image, serial libheif scheduling is used. Codec worker threads
// run entirely inside native calls. Nested backend calls must count just once.
void begin_native() {
    if (active && depth++ == 0) native_start = Clock::now();
}

void end_native() {
    if (active && --depth == 0) {
        counters.native_ns += ns(Clock::now() - native_start);
        ++counters.calls;
    }
}

void add_caller(Clock::duration elapsed) {
    if (active) counters.caller_ns += ns(elapsed);
}

void* record(void* ptr, size_t bytes) noexcept {
    if (!active || !ptr) return ptr;
    std::lock_guard<std::mutex> lock(mutex);
    if (live > std::numeric_limits<uint64_t>::max() - bytes ||
        !sizes.emplace(ptr, Allocation{bytes, samples.size()}).second) {
        counters.invalid = true;
        return ptr;
    }
    live += bytes;
    if (track_output) samples.push_back(live);
    if (live > counters.peak_bytes) counters.peak_bytes = live;
    ++counters.allocations;
    return ptr;
}

void release(void* ptr) noexcept {
    if (!active || !ptr) return;
    std::lock_guard<std::mutex> lock(mutex);
    const auto it = sizes.find(ptr);
    if (it == sizes.end()) return; // An allocation predating this operation.
    const auto allocation = it->second;
    for (size_t i = 0; i < output_count; ++i) {
        if (outputs[i].birth == allocation.birth) outputs[i].end = samples.size();
    }
    live -= allocation.bytes;
    sizes.erase(it);
}
} // namespace meter

// GNU ld --wrap applies only to references in the dedicated libheif heap
// build. Pass the exact original pointer to the matching allocator.
extern "C" {
void* __wrap_malloc(size_t n) { return meter::record(std::malloc(n), n); }
void* __wrap_calloc(size_t n, size_t size) {
    return meter::record(std::calloc(n, size), n * size);
}
void __wrap_free(void* p) { meter::release(p); std::free(p); }
void* __wrap__Znwm(size_t n) { return meter::record(::operator new(n), n); }
void* __wrap__Znam(size_t n) { return meter::record(::operator new[](n), n); }
void* __wrap__ZnwmRKSt9nothrow_t(size_t n, const std::nothrow_t& tag) noexcept {
    return meter::record(::operator new(n, tag), n);
}
void* __wrap__ZnamRKSt9nothrow_t(size_t n, const std::nothrow_t& tag) noexcept {
    return meter::record(::operator new[](n, tag), n);
}
void __wrap__ZdlPv(void* p) noexcept { meter::release(p); ::operator delete(p); }
void __wrap__ZdaPv(void* p) noexcept { meter::release(p); ::operator delete[](p); }
void __wrap__ZdlPvm(void* p, size_t) noexcept { __wrap__ZdlPv(p); }
void __wrap__ZdaPvm(void* p, size_t) noexcept { __wrap__ZdaPv(p); }
}
