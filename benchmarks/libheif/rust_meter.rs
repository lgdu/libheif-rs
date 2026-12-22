// SPDX-License-Identifier: LGPL-3.0-or-later
//! Count only direct Rust heap allocations during a single synchronous
//! operation in an isolated Linux process. Native codecs use their own allocator.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};

struct Meter;
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forward every request to System unchanged. The bookkeeping uses
// only atomics, cannot allocate, and never reads the allocated memory.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller supplies the layout required by GlobalAlloc.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() && ACTIVE.load(Relaxed) {
            let n = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
            PEAK.fetch_max(n, Relaxed);
            COUNT.fetch_add(1, Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ACTIVE.load(Relaxed) {
            LIVE.fetch_sub(layout.size(), Relaxed);
        }
        // SAFETY: all allocations come from System with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static METER: Meter = Meter;

/// Provision one caller-owned frame before the isolated library call. Touch
/// every byte so the run represents reuse of resident pages. Report the cost
/// of this preparation separately, including allocation and the first write.
pub fn caller_buffer(size: usize) -> Result<(Vec<u8>, u128), &'static str> {
    if size == 0 || size > heif_pixels::MAX_PIXELS as usize * 6 {
        return Err("invalid frame size");
    }
    let start = std::time::Instant::now();
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| "frame too large")?;
    bytes.resize(size, 0xa5);
    std::hint::black_box(bytes.as_slice());
    Ok((bytes, start.elapsed().as_nanos()))
}

pub fn measure<T>(heap: bool, operation: impl FnOnce() -> T) -> (T, u128) {
    let start = std::time::Instant::now();
    ACTIVE.store(heap, Relaxed);
    let result = operation();
    ACTIVE.store(false, Relaxed);
    (result, start.elapsed().as_nanos())
}

pub fn stats(heap: bool, output: &Vec<u8>) -> Result<(usize, usize), &'static str> {
    stats_for_capacity(heap, output.capacity())
}

// Only the returned buffers may still be live. Count their allocated capacity.
pub fn stats_for_capacity(heap: bool, capacity: usize) -> Result<(usize, usize), &'static str> {
    if heap && LIVE.load(Relaxed) != capacity {
        return Err("unbalanced heap measurement");
    }
    Ok((PEAK.load(Relaxed), COUNT.load(Relaxed)))
}
