// SPDX-License-Identifier: LGPL-3.0-or-later
//! Opt-in Grid diagnostics for an isolated benchmark. Worker spans can overlap.
use std::{cell::Cell, time::Instant};

#[derive(Clone, Copy, Debug, Default)]
pub struct Stages {
    pub wall_ns: u64,
    pub codec_ns: u64,
    pub rgb_ns: u64,
    pub copy_ns: u64,
    pub tiles: usize,
    pub direct: usize,
    pub workers: usize,
}
thread_local! {
    static CURRENT: Cell<Option<Stages>> = const { Cell::new(None) };
}

fn update(f: impl FnOnce(&mut Stages)) {
    if let Some(mut s) = CURRENT.get() {
        f(&mut s);
        CURRENT.set(Some(s));
    }
}

pub(crate) fn active() -> bool {
    CURRENT.get().is_some()
}

pub(crate) fn worker<T>(enabled: bool, run: impl FnOnce() -> T) -> (T, Option<Stages>) {
    struct Restore(Option<Stages>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.set(self.0);
        }
    }
    let _restore = Restore(CURRENT.replace(enabled.then(Stages::default)));
    (run(), CURRENT.get())
}

pub(crate) fn join(other: Option<Stages>) {
    if let Some(t) = other {
        update(|s| {
            s.codec_ns += t.codec_ns;
            s.rgb_ns += t.rgb_ns;
            s.copy_ns += t.copy_ns;
            s.tiles += t.tiles;
            s.direct += t.direct;
            s.workers += t.workers;
        });
    }
}

pub(crate) fn finish(codec_ns: u64, tiles: usize) {
    update(|s| {
        s.codec_ns += codec_ns;
        s.tiles += tiles;
        s.workers += 1;
    });
}

pub(crate) fn start() -> Option<Instant> {
    active().then(Instant::now)
}

pub(crate) fn rgb(start: Option<Instant>, direct: bool) {
    if let Some(t) = start {
        update(|s| {
            s.rgb_ns += t.elapsed().as_nanos() as u64;
            s.direct += usize::from(direct);
        });
    }
}

pub(crate) fn copy(start: Option<Instant>) {
    if let Some(t) = start {
        update(|s| s.copy_ns += t.elapsed().as_nanos() as u64);
    }
}

/// The RGB span includes output stores for direct tiles and in-place expansion.
/// Copies include band lock wait and the staging of planar tiles.
pub fn profile_grid_rgb8(
    data: &[u8],
    threads: u32,
) -> Result<(crate::Image, Stages), crate::DecodeError> {
    let start = Instant::now();
    let (image, stages) = worker(true, || crate::decode_with_threads(data, threads));
    let mut stages = stages.unwrap_or_default();
    stages.wall_ns = start.elapsed().as_nanos() as u64;
    Ok((image?, stages))
}
