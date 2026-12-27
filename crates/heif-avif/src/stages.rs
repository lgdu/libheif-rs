// SPDX-License-Identifier: LGPL-3.0-or-later
//! RGB8 and HDR diagnostics. Component spans are wall nanoseconds.
//! In parallel mode grid workers contribute overlapping spans. Never
//! subtract these sums from elapsed time. No production counters.
use std::{cell::Cell, time::Instant};

use crate::{DecodeError, HdrPrimaries, IsoHdrOptions, native::Timing};

#[derive(Default, Clone, Copy, Debug)]
pub struct Stages {
    pub wall_ns: u64,
    /// Whole-process CPU consumed during this call, zero if unavailable.
    /// This assumes an isolated worker and is not a component of wall_ns.
    pub cpu_ns: u64,
    /// Initiating thread's CPU time on 64-bit Linux. Compare with cpu_ns
    /// to observe work on other threads, including native codec workers.
    pub caller_ns: u64,
    pub dav1d_ns: u64,
    /// Frame validation, colour/plane conversion and grid copies.
    pub pixels_ns: u64,
    /// HDR row processing including output stores, plus RGBA packing.
    pub compose_ns: u64,
    pub pictures: u64,
}

unsafe extern "C" {
    fn heif_rs_process_ns() -> u64;
}

fn process_ns() -> u64 {
    // SAFETY: no arguments, retained state or pointers cross the FFI boundary.
    unsafe { heif_rs_process_ns() }
}

thread_local! {
    static CURRENT: Cell<Option<Stages>> = const { Cell::new(None) };
}

pub(crate) fn active() -> bool {
    CURRENT.get().is_some()
}

pub(crate) fn codec(t: Timing) {
    if let Some(mut s) = CURRENT.get() {
        s.dav1d_ns += t.ns;
        s.pictures += 1;
        CURRENT.set(Some(s));
    }
}

/// A frame callback includes the HDR row loop. Remove those nested
/// spans from the callback total. Standalone packing runs outside it.
pub(crate) struct Span {
    start: Instant,
    prior_compose: Option<u64>,
}

pub(crate) fn pixels() -> Option<Span> {
    CURRENT.get().map(|s| Span {
        start: Instant::now(),
        prior_compose: Some(s.compose_ns),
    })
}

pub(crate) fn compose() -> Option<Span> {
    CURRENT.get().map(|_| Span {
        start: Instant::now(),
        prior_compose: None,
    })
}

impl Drop for Span {
    fn drop(&mut self) {
        let elapsed = self.start.elapsed().as_nanos() as u64;
        if let Some(mut s) = CURRENT.get() {
            if let Some(prior) = self.prior_compose {
                s.pixels_ns += elapsed - (s.compose_ns - prior);
            } else {
                s.compose_ns += elapsed;
            }
            CURRENT.set(Some(s));
        }
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "x86_64"),
    target_pointer_width = "64"
))]
fn caller_ns() -> u64 {
    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(id: i32, time: *mut Timespec) -> i32;
    }
    let mut ts = Timespec { sec: 0, nsec: 0 };
    // SAFETY: Linux LP64 timespec and CLOCK_THREAD_CPUTIME_ID. The
    // kernel writes to this local value only for the duration of the call.
    if unsafe { clock_gettime(3, &mut ts) } == 0 {
        ts.sec as u64 * 1_000_000_000 + ts.nsec as u64
    } else {
        0
    }
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "x86_64"),
    target_pointer_width = "64"
)))]
fn caller_ns() -> u64 {
    0
}

/// Start fresh counters in a scoped grid worker. Do not leak profiling
/// state to unrelated decodes or rely on global counters.
pub(crate) fn worker<T>(enabled: bool, f: impl FnOnce() -> T) -> (T, Stages) {
    if !enabled {
        return (f(), Stages::default());
    }
    CURRENT.set(Some(Stages::default()));
    let _reset = Reset;
    (f(), CURRENT.get().unwrap_or_default())
}
pub(crate) fn join(worker: Stages) {
    if let Some(mut s) = CURRENT.get() {
        s.pictures += worker.pictures;
        s.dav1d_ns += worker.dav1d_ns;
        s.pixels_ns += worker.pixels_ns;
        s.compose_ns += worker.compose_ns;
        CURRENT.set(Some(s));
    }
}

struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        CURRENT.set(None);
    }
}

/// Use the ordinary one-stop BT.2020 decode call and retain the result so
/// it can be compared with an uninstrumented worker outside the stopwatch.
pub fn profile_hdr(input: &[u8], alpha: bool) -> Result<(Vec<u8>, Stages), DecodeError> {
    let options = IsoHdrOptions {
        threads: 1,
        display_headroom_stops: Some(1.),
        output_primaries: Some(HdrPrimaries::Bt2020),
    };
    profile(|| {
        if alpha {
            Ok(crate::decode_iso_hdr_rgba_with_options(input, options)?.rgba16_le)
        } else {
            Ok(crate::decode_iso_hdr_with_options(input, options)?.rgb16_le)
        }
    })
}

/// Use the normal single-thread RGB8 path. The caller owns the complete
/// output and can compare it against an independently built decoder.
pub fn profile_rgb8(input: &[u8]) -> Result<(crate::Image, Stages), DecodeError> {
    profile(|| crate::decode_with_threads(input, 1))
}

/// Diagnostic path for one or more workers. Only wall and CPU time
/// represent the whole operation. Stage spans can overlap.
pub fn profile_rgb8_threads(
    input: &[u8],
    threads: u32,
) -> Result<(crate::Image, Stages), DecodeError> {
    profile(|| crate::decode_with_threads(input, threads))
}

fn profile<T>(decode: impl FnOnce() -> Result<T, DecodeError>) -> Result<(T, Stages), DecodeError> {
    if active() {
        return Err(DecodeError::Invalid("nested decode profile"));
    }
    CURRENT.set(Some(Stages::default()));
    let _reset = Reset;
    let cpu = process_ns();
    let caller = caller_ns();
    let start = Instant::now();
    let image = decode()?;
    let wall = start.elapsed().as_nanos() as u64;
    let mut counters = CURRENT.get().expect("profile is still active");
    counters.wall_ns = wall;
    if caller > 0 {
        counters.caller_ns = caller_ns().saturating_sub(caller);
    }
    if cpu > 0 {
        counters.cpu_ns = process_ns().saturating_sub(cpu);
    }
    Ok((image, counters))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_measurements_are_thread_local_and_leave_no_active_counters() {
        CURRENT.set(Some(Stages::default()));
        let _reset = Reset;
        assert!(matches!(
            profile_hdr(&[], false),
            Err(DecodeError::Invalid("nested decode profile"))
        ));
        std::thread::spawn(|| {
            assert!(!active());
            assert!(profile_rgb8(&[]).is_err());
            assert!(!active());
            assert!(profile_hdr(&[], true).is_err());
            assert!(!active());
        })
        .join()
        .unwrap();
        assert!(active());
    }
}
