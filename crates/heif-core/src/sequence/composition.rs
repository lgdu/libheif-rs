// SPDX-License-Identifier: LGPL-3.0-or-later
//! The bitstream stays in decode order. Index the permutation once, even for
//! overlapping edits. No extra arrays for ordinary tracks without offsets.
use super::{Error, Reader, Result, SequenceSample, table_optional, ticks};

// Most reordered videos have only a few frames of latency. Relative
// displacements also stay valid when slicing at a description boundary.
#[derive(Clone, Copy, Debug)]
struct Relative {
    physical: i8,
    rank: i8,
    extra: u8,
}

#[derive(Debug, Default)]
pub(super) struct Composition {
    pub origin: i64,
    pub preroll: usize,
    // Only allocated for HEVC with non-output samples. Decoder slots
    // include those packets. Presentation indices never do.
    // All indices are bounded by the per-track MAX_SAMPLES ceiling.
    // An explicitly timed but monotone track needs no permutation.
    timed: bool,
    relative: Vec<Relative>,
    visible: Vec<u32>,
    order: Vec<u32>,
    inverse: Vec<u32>,
    limits: Vec<u32>,
}

impl Composition {
    // A description boundary is also an output boundary, verified by select().
    pub fn window(&self, range: std::ops::Range<usize>) -> Result<Self> {
        if !self.relative.is_empty() {
            let mut relative = Vec::new();
            relative
                .try_reserve_exact(range.len())
                .map_err(|_| Error::Limit)?;
            relative.extend_from_slice(&self.relative[range]);
            return Ok(Self {
                timed: true,
                relative,
                ..Default::default()
            });
        }
        if self.order.is_empty() {
            return Ok(Self {
                timed: self.timed,
                ..Default::default()
            });
        }
        let mut result = Self {
            timed: true,
            ..Default::default()
        };
        if !self.visible.is_empty() {
            let start = self.display_index(range.start);
            let end = self.display_index(range.end);
            if start == end {
                return Err(Error::Invalid("no output in decoder run"));
            }
            result.visible.extend(
                self.visible[start..end]
                    .iter()
                    .map(|&r| r - range.start as u32),
            );
            result.preroll = result.visible[0] as usize;
        }
        for (v, source) in [
            (&mut result.order, &self.order),
            (&mut result.inverse, &self.inverse),
            (&mut result.limits, &self.limits),
        ] {
            v.try_reserve_exact(range.len()).map_err(|_| Error::Limit)?;
            v.extend(
                source[range.clone()]
                    .iter()
                    .map(|&n| n - range.start as u32),
            );
        }
        Ok(result)
    }

    pub fn reordered(&self) -> bool {
        self.timed
    }

    pub fn physical(&self, rank: usize) -> usize {
        if let Some(v) = self.relative.get(rank) {
            return rank.wrapping_add_signed(v.physical.into());
        }
        self.order.get(rank).map(|&i| i as usize).unwrap_or(rank)
    }

    pub fn rank(&self, physical: usize) -> usize {
        if let Some(v) = self.relative.get(physical) {
            return physical.wrapping_add_signed(v.rank.into());
        }
        self.inverse
            .get(physical)
            .map(|&i| i as usize)
            .unwrap_or(physical)
    }

    // An edit ending on a B picture may also need a later reference picture.
    pub fn input_end(&self, last_rank: usize) -> usize {
        if let Some(v) = self.relative.get(last_rank) {
            return last_rank + 1 + usize::from(v.extra);
        }
        self.limits
            .get(last_rank)
            .map(|&i| i as usize)
            .unwrap_or(last_rank + 1)
    }

    pub fn slot(&self, display: usize) -> usize {
        self.visible
            .get(display)
            .map(|&i| i as usize)
            .unwrap_or(display)
    }

    pub fn display_index(&self, slot: usize) -> usize {
        if self.visible.is_empty() {
            slot
        } else {
            self.visible.partition_point(|&i| (i as usize) < slot)
        }
    }

    pub fn partition(
        &self,
        samples: &[SequenceSample<'_>],
        pred: impl Fn(&SequenceSample<'_>) -> bool,
    ) -> usize {
        if !self.visible.is_empty() {
            self.visible
                .partition_point(|&rank| pred(&samples[self.order[rank as usize] as usize]))
        } else if !self.relative.is_empty() {
            let (mut lo, mut hi) = (0, self.relative.len());
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if pred(&samples[self.physical(mid)]) {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            lo
        } else if self.order.is_empty() {
            samples.partition_point(pred)
        } else {
            self.order.partition_point(|&i| pred(&samples[i as usize]))
        }
    }
}

pub(super) fn parse(
    table: &[u8],
    entries: &[super::SequenceEntry<'_>],
    samples: &mut [SequenceSample<'_>],
    duration: u64,
    keep: bool,
) -> Result<Composition> {
    let ctts = table_optional(table, b"ctts")?;
    let cslg = table_optional(table, b"cslg")?;
    if (ctts.is_some() || cslg.is_some())
        && entries.iter().any(|e| {
            !matches!(
                &e.kind,
                b"hvc1"
                    | b"hev1"
                    | b"avc1"
                    | b"avc3"
                    | b"vvc1"
                    | b"av01"
                    | b"mjpg"
                    | b"j2ki"
                    | b"uncv"
            )
        })
    {
        return Err(Error::Unsupported("non-visual composition timing"));
    }
    let last = samples.last().ok_or(Error::Invalid("empty sample table"))?;
    let decode_end = last.dts + u64::from(last.decode_duration);
    let Some(ctts) = ctts else {
        if duration != decode_end {
            return Err(Error::Invalid("media duration or sample count"));
        }
        if let Some(data) = cslg {
            validate_bounds(data, 0, 0, 0, duration)?;
        }
        return Ok(Composition::default());
    };

    let Offsets { min, max, hidden } = offsets(ctts, entries, samples, duration)?;
    let map = resolve(samples, duration, hidden, keep)?;
    if let Some(data) = cslg {
        validate_bounds(data, min, max, map.origin, duration)?;
    }
    Ok(map)
}

pub(super) struct Offsets {
    min: i64,
    max: i64,
    pub hidden: usize,
}

// A hybrid movie may reorder a picture from its initial sample table
// across the first fragment. Defer sorting until all times are known.
pub(super) fn offsets(
    ctts: &[u8],
    entries: &[super::SequenceEntry<'_>],
    samples: &mut [SequenceSample<'_>],
    duration: u64,
) -> Result<Offsets> {
    let last = samples.last().ok_or(Error::Invalid("empty sample table"))?;
    let decode_end = last.dts + u64::from(last.decode_duration);
    let mut r = Reader(ctts);
    let (version, _) = r.full(1, 0)?;
    let runs = r.uint(4)?;
    let count = samples.len();
    if runs > count || r.0.len() != runs * 8 {
        return Err(Error::Invalid("composition table size"));
    }
    // Reuse the not-yet-published pts field for signed clock bits. Only
    // resolve() publishes normalized presentation times to the caller.
    let mut pos = 0;
    let (mut min, mut max) = (i64::MAX, i64::MIN);
    let mut hidden = 0;
    let mut hidden_ticks = 0;
    for _ in 0..runs {
        let n = r.uint(4)?;
        let raw = r.uint(4)? as u32;
        if n == 0 || n > count - pos {
            return Err(Error::Invalid("composition run"));
        }
        let offset = if version == 0 {
            i64::from(raw)
        } else {
            i64::from(raw as i32)
        };
        // ISO/IEC 14496-15 8.4.9. INT_MIN is a non-output marker only
        // in v1. It consumes decode time but has no composition time.
        if offset == i64::from(i32::MIN) {
            if samples[pos..pos + n].iter().any(|s| {
                !matches!(
                    &entries[s.description_index as usize - 1].kind,
                    b"hvc1" | b"hev1"
                )
            }) {
                return Err(Error::Unsupported("non-output marker requires HEVC"));
            }
            hidden += n;
            for s in &mut samples[pos..pos + n] {
                hidden_ticks += u64::from(s.decode_duration);
                s.pts = i64::MIN as u64;
            }
        } else {
            min = min.min(offset);
            max = max.max(offset);
            // DTS <= MAX_SAMPLES * u32::MAX, so even unsigned offsets fit.
            for s in &mut samples[pos..pos + n] {
                s.pts = (s.dts as i64 + offset) as u64;
            }
        }
        pos += n;
    }
    if pos != count || hidden == count || decode_end - hidden_ticks != duration {
        return Err(Error::Invalid("composition count or duration"));
    }

    Ok(Offsets { min, max, hidden })
}

// A uniform display clock permits direct rank lookup. Validate a complete
// permutation before publishing a single normalized timestamp. For callers
// requesting only samples, the not-yet-published duration doubles as a
// visited flag, eliminating the sort and the temporary order vector.
fn uniform(
    samples: &mut [SequenceSample<'_>],
    duration: u64,
    keep: bool,
) -> Result<Option<Composition>> {
    let count = samples.len();
    let step = duration / count as u64;
    if step == 0 || step > u64::from(u32::MAX) || step * count as u64 != duration {
        return Ok(None);
    }
    let origin = samples
        .iter()
        .map(|s| s.pts as i64)
        .min()
        .ok_or(Error::Invalid("empty sequence"))?;
    let rank = |stamp: u64| (stamp.wrapping_sub(origin as u64) / step) as usize;
    for (i, s) in samples.iter().enumerate() {
        let delta = s.pts.wrapping_sub(origin as u64);
        if delta >= duration
            || delta % step != 0
            || (keep && i.abs_diff(rank(s.pts)) > 127)
            || (!keep && s.duration == 0)
        {
            return Ok(None);
        }
    }
    let mut map = Composition {
        origin,
        timed: true,
        ..Default::default()
    };
    if keep {
        map.relative
            .try_reserve_exact(count)
            .map_err(|_| Error::Limit)?;
        map.relative.resize(
            count,
            Relative {
                physical: i8::MIN,
                rank: 0,
                extra: 0,
            },
        );
    }
    for i in 0..count {
        let r = rank(samples[i].pts);
        if keep {
            if map.relative[r].physical != i8::MIN {
                return Err(Error::Invalid("duplicate or out-of-range composition time"));
            }
            let delta = (i as isize - r as isize) as i8;
            map.relative[r].physical = delta;
            map.relative[i].rank = -delta;
        } else if std::mem::replace(&mut samples[r].duration, 0) == 0 {
            return Err(Error::Invalid("duplicate or out-of-range composition time"));
        }
    }
    let mut extra = 0u8;
    for v in &mut map.relative {
        extra = extra.saturating_sub(1).max(v.physical.max(0) as u8);
        v.extra = extra;
    }
    for s in samples {
        s.pts = s.pts.wrapping_sub(origin as u64);
        s.duration = step as u32;
    }
    Ok(Some(map))
}

// Both ctts and fragmented trun offsets feed the same presentation index.
// The caller bounds decode times, verifies media duration and marks hidden
// HEVC samples with i64::MIN before passing the physical times here.
pub(super) fn resolve(
    samples: &mut [SequenceSample<'_>],
    duration: u64,
    hidden: usize,
    keep: bool,
) -> Result<Composition> {
    let count = samples.len();
    if hidden >= count || count > super::MAX_SAMPLES {
        return Err(Error::Invalid("composition count or duration"));
    }
    let mut map = Composition {
        timed: true,
        ..Default::default()
    };
    let ordered = hidden == 0
        && samples
            .windows(2)
            .all(|w| (w[0].pts as i64) < w[1].pts as i64);
    if !ordered && hidden == 0 {
        if let Some(index) = uniform(samples, duration, keep)? {
            return Ok(index);
        }
    }
    let mut order = Vec::new();
    if !ordered {
        order
            .try_reserve_exact(count - hidden)
            .map_err(|_| Error::Limit)?;
        for (i, s) in samples.iter_mut().enumerate() {
            if s.pts as i64 == i64::MIN {
                s.pts = 0;
                s.duration = 0;
            } else {
                order.push(i as u32);
            }
        }
        if order.len() != count - hidden {
            return Err(Error::Invalid("composition count or duration"));
        }
        if keep && hidden != 0 {
            map.visible
                .try_reserve_exact(order.len())
                .map_err(|_| Error::Limit)?;
            map.visible.extend_from_slice(&order);
            map.preroll = order[0] as usize;
        }
        order.sort_unstable_by_key(|&i| samples[i as usize].pts as i64);
    }
    let physical = |rank: usize| if ordered { rank } else { order[rank] as usize };
    map.origin = samples[physical(0)].pts as i64;
    // The next raw timestamp is still untouched when normalizing in
    // presentation order. Physical-only callers never need inverse maps.
    for rank in 0..count - hidden {
        let i = physical(rank);
        let end = if rank + 1 == count - hidden {
            duration
        } else {
            (samples[physical(rank + 1)].pts as i64 - map.origin) as u64
        };
        let s = &mut samples[i];
        s.pts = (s.pts as i64 - map.origin) as u64;
        s.duration = end
            .checked_sub(s.pts)
            .and_then(|d| u32::try_from(d).ok())
            .filter(|&d| d != 0)
            .ok_or(Error::Invalid("duplicate or out-of-range composition time"))?;
    }
    if !keep || ordered {
        return Ok(map);
    }
    if hidden == 0 {
        map.order = order;
    } else {
        // Hidden packet slots stay at their physical positions.
        map.order
            .try_reserve_exact(count)
            .map_err(|_| Error::Limit)?;
        map.order.extend(0..count as u32);
        for (&slot, &i) in map.visible.iter().zip(&order) {
            map.order[slot as usize] = i;
        }
        map.inverse = order;
    }
    map.inverse
        .try_reserve_exact(count - map.inverse.len())
        .map_err(|_| Error::Limit)?;
    map.inverse.resize(count, 0);
    map.limits
        .try_reserve_exact(count)
        .map_err(|_| Error::Limit)?;
    let mut limit = 0;
    for (rank, &i) in map.order.iter().enumerate() {
        limit = limit.max(i + 1);
        map.limits.push(limit);
        map.inverse[i as usize] = rank as u32;
    }
    Ok(map)
}

// cslg summarizes the offsets. The buffering shift is not another edit.
fn validate_bounds(data: &[u8], min: i64, max: i64, origin: i64, duration: u64) -> Result<()> {
    let mut r = Reader(data);
    let (v, _) = r.full(1, 0)?;
    let mut signed = || -> Result<i64> {
        let n = ticks(&mut r, v)?;
        Ok(if v == 0 {
            i64::from(n as i32)
        } else {
            n as i64
        })
    };
    let (shift, lo, hi, start, end) = (signed()?, signed()?, signed()?, signed()?, signed()?);
    r.end()?;
    if shift < 0
        || shift < -min
        || (lo, hi) != (min, max)
        || (start != 0 && start != origin)
        || (end != 0 && end != origin + duration as i64)
    {
        return Err(Error::Invalid("composition bounds"));
    }
    Ok(())
}
