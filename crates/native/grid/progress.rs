// SPDX-License-Identifier: LGPL-3.0-or-later
//! Scoped Grid events. Like libheif, check cancellation just before
//! dispatch and drain every admitted tile including the cancelling one.
use super::{Invalid, Limit, Result, Unsupported, planar};
use crate::{PlanarImage, PlanarInfo};
use heif_pixels::{GridProgress, ItemPlaneOptions, reserve_pixels};
use std::sync::{Mutex, mpsc::sync_channel};

pub(crate) enum Progress<'a> {
    Serial(Option<&'a mut dyn FnMut(usize, usize) -> bool>),
    Shared(Observed<'a>),
}

#[derive(Clone, Copy)]
pub(crate) struct Observed<'a> {
    pub events: &'a dyn GridProgress,
    pub workers: u32,
    pub options: ItemPlaneOptions,
}

impl Observed<'_> {
    /// Only the first grid on a path opens a pool. Child grids run on
    /// that pool's workers and each starts a fresh progress counter.
    pub(super) fn nested(self) -> Self {
        Self { workers: 0, ..self }
    }

    pub(super) fn assemble(
        self,
        size: (u32, u32),
        (columns, rows): (u32, u32),
        tile: (u32, u32),
        largest: u64,
        decode: impl Fn(usize) -> Result<PlanarImage> + Sync,
    ) -> Result<PlanarImage> {
        let count = (columns * rows) as usize;
        let budget = (self.workers as usize)
            .min(count)
            .min(((16 << 20) / largest.max(1)).max(1) as usize);
        // The first usable child establishes the output format, even
        // when a non-strict parent skipped its first cancelled child.
        let result = Mutex::new((None, 0, false));
        let run = |i| {
            let (decoded, skipped) = match decode(i) {
                Ok(image) => (Some(image), false),
                Err(Invalid("skipped plugin tile")) if !self.options.strict => (None, true),
                Err(Invalid("grid cancelled")) if !self.options.strict => {
                    self.events.skipped_cancelled_tile();
                    (None, false)
                }
                Err(error) => return Err(error),
            };
            let mut state = result.lock().map_err(|_| Invalid("grid worker"))?;
            if let Some(decoded) = decoded {
                if (decoded.width, decoded.height) != tile {
                    return Err(Invalid("transformed tile dimensions"));
                }
                if state.0.is_none() {
                    let format = decoded.format;
                    if (columns > 1 && tile.0 as usize % format.chroma_divisor() != 0)
                        || (rows > 1 && tile.1 as usize % format.chroma_divisor_y() != 0)
                    {
                        return Err(Unsupported("unaligned grid tiles"));
                    }
                    let (width, height) = size;
                    let len = PlanarInfo::required_bytes(width, height, format).ok_or(Limit)?;
                    let mut bytes = reserve_pixels(len)?;
                    bytes.resize(len, 0);
                    state.0 = Some(PlanarImage {
                        width,
                        height,
                        format,
                        source_color: decoded.source_color,
                        bytes,
                    });
                }
                let canvas = state.0.as_mut().ok_or(Invalid("missing grid canvas"))?;
                planar::paste(
                    canvas,
                    &decoded,
                    i % columns as usize * tile.0 as usize,
                    i / columns as usize * tile.1 as usize,
                )?;
            }
            state.2 |= skipped;
            state.1 += 1;
            self.events.advance(state.1);
            Ok(())
        };
        self.events.start(count);
        self.events.advance(0);
        let cancelled = self.dispatch(count, budget, run)?;
        self.events.end();
        if cancelled {
            return Err(Invalid("grid cancelled"));
        }
        let (canvas, _, skipped) = result.into_inner().map_err(|_| Invalid("grid worker"))?;
        canvas.ok_or(if skipped {
            Invalid("grid plugin failed")
        } else {
            Invalid("grid cancelled")
        })
    }

    fn dispatch(
        self,
        count: usize,
        workers: usize,
        run: impl Fn(usize) -> Result<()> + Sync,
    ) -> Result<bool> {
        if workers == 0 {
            for i in 0..count {
                let stop = self.events.cancel();
                run(i)?;
                if stop {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        // One outstanding task per worker. Reclaim the oldest slot
        // before checking for cancellation, as in grid.cc. A dropped
        // sender wakes idle workers and scope joins them on every exit.
        std::thread::scope(|scope| {
            let mut slots = Vec::with_capacity(workers);
            let mut submitted = 0usize;
            let mut stop = false;
            for i in 0..count {
                let slot = i % workers;
                if i < workers {
                    let (submit, jobs) = sync_channel(1);
                    let (complete, results) = sync_channel(1);
                    let task = &run;
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || {
                            for job in jobs {
                                if complete.send(task(job)).is_err() {
                                    break;
                                }
                            }
                        })
                        .map_err(|_| Limit)?;
                    slots.push((submit, results));
                } else {
                    slots[slot].1.recv().map_err(|_| Invalid("grid worker"))??;
                }
                stop = self.events.cancel();
                slots[slot].0.send(i).map_err(|_| Invalid("grid worker"))?;
                submitted += 1;
                if stop {
                    break;
                }
            }
            for i in submitted.saturating_sub(workers)..submitted {
                slots[i % workers]
                    .1
                    .recv()
                    .map_err(|_| Invalid("grid worker"))??;
            }
            Ok(stop)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heif_pixels::{ENCODE_COLOR, Format};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    #[derive(Default)]
    struct Recorder {
        stop: usize,
        polls: AtomicUsize,
        warnings: AtomicUsize,
        events: Mutex<Vec<(char, usize)>>,
    }

    impl Recorder {
        fn observe(&self, workers: u32, strict: bool) -> Observed<'_> {
            Observed {
                events: self,
                workers,
                options: ItemPlaneOptions {
                    strict,
                    ..Default::default()
                },
            }
        }
        fn record(&self, event: char, n: usize) {
            self.events.lock().unwrap().push((event, n));
        }
    }

    impl GridProgress for Recorder {
        fn workers(&self) -> u32 {
            0
        }
        fn start(&self, total: usize) {
            self.record('S', total);
        }
        fn advance(&self, n: usize) {
            self.record('P', n);
        }
        fn end(&self) {
            self.record('E', 0);
        }
        fn cancel(&self) -> bool {
            self.polls.fetch_add(1, Relaxed) + 1 == self.stop
        }
        fn skipped_cancelled_tile(&self) {
            self.warnings.fetch_add(1, Relaxed);
        }
    }

    fn gray(value: u8) -> PlanarImage {
        PlanarImage {
            width: 1,
            height: 1,
            format: Format::I400,
            source_color: ENCODE_COLOR,
            bytes: vec![value],
        }
    }

    #[test]
    fn cancel_drains_admitted_workers_including_last_tile() {
        for workers in [0, 1, 3] {
            let record = Recorder {
                stop: 5,
                ..Default::default()
            };
            let calls = Mutex::new(Vec::new());
            let caller = std::thread::current().id();
            let result = record
                .observe(workers, false)
                .assemble((7, 1), (7, 1), (1, 1), 1, |i| {
                    assert_eq!(caller == std::thread::current().id(), workers == 0);
                    calls.lock().unwrap().push(i);
                    Ok(gray(255))
                });
            assert!(matches!(result, Err(Invalid("grid cancelled"))));
            assert_eq!(record.polls.load(Relaxed), 5);
            let mut jobs = calls.into_inner().unwrap();
            jobs.sort_unstable();
            assert_eq!(jobs, [0, 1, 2, 3, 4]);
            assert_eq!(
                record.events.into_inner().unwrap(),
                [
                    ('S', 7),
                    ('P', 0),
                    ('P', 1),
                    ('P', 2),
                    ('P', 3),
                    ('P', 4),
                    ('P', 5),
                    ('E', 0)
                ]
            );
        }
    }

    #[test]
    fn nested_cancellation_skips_tile_only_in_non_strict_mode() {
        for strict in [false, true] {
            let record = Recorder {
                stop: 2,
                ..Default::default()
            };
            let obs = record.observe(0, strict);
            let result = obs.assemble((4, 1), (2, 1), (2, 1), 2, |i| {
                obs.nested().assemble((2, 1), (2, 1), (1, 1), 1, |j| {
                    Ok(gray((2 * i + j + 1) as u8))
                })
            });
            let mut events = vec![('S', 2), ('P', 0), ('S', 2), ('P', 0), ('P', 1), ('E', 0)];
            if strict {
                assert!(matches!(result, Err(Invalid("grid cancelled"))));
                assert_eq!(record.warnings.load(Relaxed), 0);
            } else {
                assert_eq!(result.unwrap().bytes, [0, 0, 3, 4]);
                assert_eq!(record.warnings.load(Relaxed), 1);
                events.extend([
                    ('P', 1),
                    ('S', 2),
                    ('P', 0),
                    ('P', 1),
                    ('P', 2),
                    ('E', 0),
                    ('P', 2),
                    ('E', 0),
                ]);
            }
            assert_eq!(record.events.into_inner().unwrap(), events);
        }
    }
}
