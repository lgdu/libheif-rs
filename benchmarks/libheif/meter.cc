// SPDX-License-Identifier: LGPL-3.0-or-later
// This support library is linked separately. Its own allocations, those of the
// driver and those inside the codec DSOs never pass through the heap counters.
#include "meter.h"
#include <cstdlib>
#include <limits>
#include <mutex>
#include <new>
#include <unordered_map>

namespace meter {
namespace {
Stats counters;
bool active = false;
Clock::time_point native_start;
unsigned depth = 0;
std::mutex mutex;
std::unordered_map<void*, size_t> sizes;
uint64_t live = 0;

uint64_t ns(Clock::duration delta) {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(delta).count();
}
} // namespace

void start() {
    counters = {};
    sizes.clear();
    live = 0;
    depth = 0;
    active = true;
}

void stop() {
    if (depth) counters.invalid = true;
    active = false;
}

Stats stats() { return counters; }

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
    if (!sizes.emplace(ptr, bytes).second || live > std::numeric_limits<uint64_t>::max() - bytes) {
        counters.invalid = true;
        return ptr;
    }
    live += bytes;
    if (live > counters.peak_bytes) counters.peak_bytes = live;
    ++counters.allocations;
    return ptr;
}

void release(void* ptr) noexcept {
    if (!active || !ptr) return;
    std::lock_guard<std::mutex> lock(mutex);
    const auto it = sizes.find(ptr);
    if (it == sizes.end()) return; // An allocation predating this operation.
    live -= it->second;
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
