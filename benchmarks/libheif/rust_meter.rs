// SPDX-License-Identifier: LGPL-3.0-or-later
//! Count only direct Rust heap allocations during a single synchronous
//! operation in an isolated Linux process. Native codecs use their own allocator.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::UnsafeCell,
    fmt,
    sync::atomic::{
        AtomicBool,
        Ordering::{Acquire, Release},
    },
};

struct Meter;
static ACTIVE: AtomicBool = AtomicBool::new(false);

// Only live allocations need records. Removing a record preserves creation
// order, including when System reuses the address of a freed allocation.
#[derive(Clone, Copy)]
struct Allocation {
    address: usize,
    size: usize,
    previous_peak: usize,
}

const MAX_LIVE: usize = 4096;
struct Ledger {
    entries: [Allocation; MAX_LIVE],
    used: usize,
    live: usize,
    peak: usize,
    count: usize,
    error: Option<&'static str>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stats {
    peak: usize,
    count: usize,
    working_peak: usize,
    excluded: usize,
}

impl fmt::Display for Stats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} {} {}",
            self.peak, self.count, self.working_peak, self.excluded
        )
    }
}

impl Ledger {
    const fn new() -> Self {
        Self {
            entries: [Allocation {
                address: 0,
                size: 0,
                previous_peak: 0,
            }; MAX_LIVE],
            used: 0,
            live: 0,
            peak: 0,
            count: 0,
            error: None,
        }
    }

    fn reset(&mut self) {
        self.used = 0;
        self.live = 0;
        self.peak = 0;
        self.count = 0;
        self.error = None;
    }

    fn add(&mut self, address: usize, size: usize) {
        if self.error.is_some() {
            return;
        }
        let Some(entry) = self.entries.get_mut(self.used) else {
            self.error = Some("heap meter live allocation limit");
            return;
        };
        let (Some(live), Some(count)) = (self.live.checked_add(size), self.count.checked_add(1))
        else {
            self.error = Some("heap meter overflow");
            return;
        };
        *entry = Allocation {
            address,
            size,
            previous_peak: self.peak,
        };
        self.used += 1;
        self.live = live;
        self.peak = self.peak.max(live);
        self.count = count;
    }

    fn remove(&mut self, address: usize, size: usize) {
        if self.error.is_some() {
            return;
        }
        let entries = &mut self.entries[..self.used];
        let Some(i) = entries.iter().rposition(|entry| entry.address == address) else {
            self.error = Some("free of untracked allocation");
            return;
        };
        if entries[i].size != size || size > self.live {
            self.error = Some("invalid heap meter layout");
            return;
        }
        entries.copy_within(i + 1.., i);
        self.used -= 1;
        self.live -= size;
    }

    fn totals(&self, capacity: usize) -> Result<(usize, usize), &'static str> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if self.live != capacity {
            return Err("unbalanced heap measurement");
        }
        Ok((self.peak, self.count))
    }

    fn stats(&self, outputs: &[&Vec<u8>]) -> Result<Stats, &'static str> {
        let capacity = outputs
            .iter()
            .try_fold(0usize, |n, v| n.checked_add(v.capacity()))
            .ok_or("output capacity overflow")?;
        let (peak, count) = self.totals(capacity)?;
        if self.used != outputs.iter().filter(|v| v.capacity() != 0).count() {
            return Err("unexpected live allocation count");
        }
        // Only the final output buffers are still live. Between two such
        // allocations the exclusion is constant. Each saved prefix peak may
        // include earlier intervals, but those have already contributed with
        // a smaller exclusion. Taking the maximum therefore remains exact.
        let mut excluded = 0;
        let mut working_peak = 0;
        for entry in &self.entries[..self.used] {
            let output = outputs
                .iter()
                .find(|v| v.as_ptr().addr() == entry.address && v.capacity() == entry.size)
                .ok_or("live allocation is not an output buffer")?;
            working_peak = working_peak.max(entry.previous_peak - excluded);
            excluded += output.len();
        }
        working_peak = working_peak.max(peak - excluded);
        Ok(Stats {
            peak,
            count,
            working_peak,
            excluded,
        })
    }
}

// A global allocator cannot use locks that might themselves allocate. The
// critical section only touches the fixed table, never System or user code.
struct Tracker {
    busy: AtomicBool,
    ledger: UnsafeCell<Ledger>,
}

// SAFETY: with_ledger serializes all access using acquire/release ordering.
unsafe impl Sync for Tracker {}

static TRACKER: Tracker = Tracker {
    busy: AtomicBool::new(false),
    ledger: UnsafeCell::new(Ledger::new()),
};

fn with_ledger<T>(f: impl FnOnce(&mut Ledger) -> T) -> T {
    while TRACKER
        .busy
        .compare_exchange_weak(false, true, Acquire, Acquire)
        .is_err()
    {
        std::hint::spin_loop();
    }
    // SAFETY: the lock grants exclusive access and the reference cannot
    // escape the closure. No operation on the ledger allocates.
    let result = f(unsafe { &mut *TRACKER.ledger.get() });
    TRACKER.busy.store(false, Release);
    result
}

// SAFETY: forward every request to System unchanged. Record only address
// and size without reading the allocation or recursively allocating.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller supplies the layout required by GlobalAlloc.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() && ACTIVE.load(Acquire) {
            with_ledger(|ledger| ledger.add(ptr.addr(), layout.size()));
        }
        ptr
    }

    // Keep the production zeroed allocation path. The trait default would
    // turn a lazy calloc into an eager write of every output page.
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller supplies the layout required by GlobalAlloc.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() && ACTIVE.load(Acquire) {
            with_ledger(|ledger| ledger.add(ptr.addr(), layout.size()));
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ACTIVE.load(Acquire) {
            with_ledger(|ledger| ledger.remove(ptr.addr(), layout.size()));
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
    if heap {
        with_ledger(Ledger::reset);
    }
    let start = std::time::Instant::now();
    ACTIVE.store(heap, Release);
    let result = operation();
    ACTIVE.store(false, Release);
    (result, start.elapsed().as_nanos())
}

pub fn stats(heap: bool, outputs: &[&Vec<u8>]) -> Result<Stats, &'static str> {
    if !heap {
        return Ok(Stats::default());
    }
    if outputs.is_empty() {
        let (peak, count) = stats_for_capacity(true, 0)?;
        return Ok(Stats {
            peak,
            count,
            working_peak: peak,
            excluded: 0,
        });
    }
    with_ledger(|ledger| ledger.stats(outputs))
}

// Preserve the collection index worker's original peak and count protocol.
pub fn stats_for_capacity(heap: bool, capacity: usize) -> Result<(usize, usize), &'static str> {
    if heap {
        with_ledger(|ledger| ledger.totals(capacity))
    } else {
        Ok((0, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(capacity: usize, len: usize) -> Vec<u8> {
        let mut bytes = vec![0; capacity];
        bytes.truncate(len);
        bytes
    }

    #[test]
    fn keeps_early_peak_and_reused_address() {
        let bytes = buffer(128, 120);
        let ptr = bytes.as_ptr().addr();
        let mut ledger = Ledger::new();
        // The earlier allocation had the same address and size, but was
        // not the returned buffer and must count in full.
        ledger.add(ptr, 128);
        ledger.remove(ptr, 128);
        ledger.add(ptr, 128);
        ledger.add(1, 40);
        ledger.remove(1, 40);
        let stats = ledger.stats(&[&bytes]).unwrap();
        assert_eq!(stats.to_string(), "168 3 128 120");
    }

    #[test]
    fn keeps_temporary_copy_and_unused_capacity() {
        let bytes = buffer(128, 100);
        let mut ledger = Ledger::new();
        ledger.add(1, 90);
        ledger.add(bytes.as_ptr().addr(), 128);
        ledger.remove(1, 90);
        let stats = ledger.stats(&[&bytes]).unwrap();
        assert_eq!(stats.to_string(), "218 2 118 100");
    }

    #[test]
    fn excludes_each_alpha_output_only_after_it_is_allocated() {
        let color = buffer(128, 120);
        let alpha = buffer(64, 60);
        let mut ledger = Ledger::new();
        ledger.add(color.as_ptr().addr(), 128);
        ledger.add(1, 48);
        ledger.remove(1, 48);
        ledger.add(alpha.as_ptr().addr(), 64);
        ledger.add(2, 35);
        ledger.remove(2, 35);
        // The working peak occurs between the two output allocations:
        // 8 spare bytes plus 48 temporary bytes, instead of 12 + 35 later.
        let stats = ledger.stats(&[&alpha, &color]).unwrap();
        assert_eq!(stats.to_string(), "227 4 56 180");
    }

    #[test]
    fn rejects_wrong_output_pointer_and_overflow() {
        let bytes = buffer(64, 64);
        let mut ledger = Ledger::new();
        ledger.add(1, 64);
        assert!(ledger.stats(&[&bytes]).is_err());
        assert!(ledger.stats(&[]).is_err());
        ledger.remove(1, 64);
        assert_eq!(ledger.stats(&[]).unwrap().to_string(), "64 1 64 0");
        for i in 1..=MAX_LIVE {
            ledger.add(i, 1);
        }
        assert!(ledger.totals(MAX_LIVE).is_ok());
        ledger.add(MAX_LIVE + 1, 1);
        assert!(ledger.totals(MAX_LIVE).is_err());
        ledger.reset();
        ledger.remove(1, 1);
        assert!(ledger.totals(0).is_err());
        assert_eq!(
            super::stats(false, &[&bytes]).unwrap().to_string(),
            "0 0 0 0"
        );
    }
}
