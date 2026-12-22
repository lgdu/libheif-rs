// SPDX-License-Identifier: LGPL-3.0-or-later
//! Isolated Linux worker. Only the synchronous decoder call can allocate
//! while heap tracking is active. dav1d uses its own native allocator.
use heif_avif::bench;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    env,
    io::{self, Read, Write},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    time::Instant,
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

fn worker() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let mode = args.next().ok_or("missing mode")?;
    if mode == "info" {
        println!(
            "{}\t{}\t{}",
            bench::version(),
            bench::full_range_kernel(),
            env!("HEIF_RUSTC")
        );
        return Ok(());
    }
    if !matches!(mode.as_str(), "time" | "heap" | "verify420") {
        return Err("invalid worker mode".into());
    }
    let threads = args.next().ok_or("missing threads")?.parse()?;
    let emit = args.next().as_deref() == Some("emit");
    let mut input = Vec::new();
    io::stdin().lock().read_to_end(&mut input)?;
    let mut stats = bench::Timing::default();
    let timer = (mode == "time").then_some(&mut stats);
    let planar = mode == "verify420";
    let heap = mode == "heap";
    let start = Instant::now();
    ACTIVE.store(heap, Relaxed);
    let result = bench::decode(&input, threads, planar, timer);
    ACTIVE.store(false, Relaxed);
    let elapsed = start.elapsed().as_nanos();
    let frame = result?;
    if emit {
        let mut out = io::stdout().lock();
        if planar {
            out.write_all(&frame.color.primaries.to_be_bytes())?;
            out.write_all(&frame.color.transfer.to_be_bytes())?;
            out.write_all(&frame.color.matrix.to_be_bytes())?;
            out.write_all(&[u8::from(frame.color.full_range)])?;
        }
        out.write_all(&frame.bytes)?;
    } else {
        // All staging buffers must be gone. Only the returned Vec remains.
        if heap && LIVE.load(Relaxed) != frame.bytes.capacity() {
            return Err("unbalanced heap measurement".into());
        }
        println!(
            "{} {} {} {} {} {} {} {}",
            frame.width,
            frame.height,
            frame.bytes.len(),
            elapsed,
            stats.ns,
            stats.calls,
            PEAK.load(Relaxed),
            COUNT.load(Relaxed)
        );
    }
    Ok(())
}

fn main() {
    if let Err(e) = worker() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
