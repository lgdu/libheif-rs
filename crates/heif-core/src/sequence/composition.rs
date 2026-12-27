// SPDX-License-Identifier: LGPL-3.0-or-later
//! The bitstream stays in decode order. Index the permutation once, even for
//! overlapping edits. No extra arrays for ordinary tracks without offsets.
use super::{Error, Reader, Result, SequenceSample, table_optional, ticks};

#[derive(Debug, Default)]
pub(super) struct Composition {
    pub origin: i64,
    pub preroll: usize,
    // Only allocated for HEVC with non-output samples. Decoder slots
    // include those packets. Presentation indices never do.
    visible: Vec<usize>,
    order: Vec<usize>,
    inverse: Vec<usize>,
    limits: Vec<usize>,
}

impl Composition {
    // A description boundary is also an output boundary, verified by select().
    pub fn window(&self, range: std::ops::Range<usize>) -> Result<Self> {
        if self.order.is_empty() {
            return Ok(Self::default());
        }
        let mut result = Self::default();
        if !self.visible.is_empty() {
            let start = self.display_index(range.start);
            let end = self.display_index(range.end);
            if start == end {
                return Err(Error::Invalid("no output in decoder run"));
            }
            result
                .visible
                .extend(self.visible[start..end].iter().map(|&r| r - range.start));
            result.preroll = result.visible[0];
        }
        for (v, source) in [
            (&mut result.order, &self.order),
            (&mut result.inverse, &self.inverse),
            (&mut result.limits, &self.limits),
        ] {
            v.try_reserve_exact(range.len()).map_err(|_| Error::Limit)?;
            v.extend(source[range.clone()].iter().map(|&n| n - range.start));
        }
        Ok(result)
    }

    pub fn reordered(&self) -> bool {
        !self.order.is_empty()
    }

    pub fn physical(&self, rank: usize) -> usize {
        self.order.get(rank).copied().unwrap_or(rank)
    }

    pub fn rank(&self, physical: usize) -> usize {
        self.inverse.get(physical).copied().unwrap_or(physical)
    }

    // An edit ending on a B picture may also need a later reference picture.
    pub fn input_end(&self, last_rank: usize) -> usize {
        self.limits.get(last_rank).copied().unwrap_or(last_rank + 1)
    }

    pub fn slot(&self, display: usize) -> usize {
        self.visible.get(display).copied().unwrap_or(display)
    }

    pub fn display_index(&self, slot: usize) -> usize {
        if self.visible.is_empty() {
            slot
        } else {
            self.visible.partition_point(|&i| i < slot)
        }
    }

    pub fn partition(
        &self,
        samples: &[SequenceSample<'_>],
        pred: impl Fn(&SequenceSample<'_>) -> bool,
    ) -> usize {
        if !self.visible.is_empty() {
            self.visible
                .partition_point(|&rank| pred(&samples[self.order[rank]]))
        } else if self.order.is_empty() {
            samples.partition_point(pred)
        } else {
            self.order.partition_point(|&i| pred(&samples[i]))
        }
    }
}

pub(super) fn parse(
    table: &[u8],
    entries: &[super::SequenceEntry<'_>],
    samples: &mut [SequenceSample<'_>],
    duration: u64,
) -> Result<Composition> {
    let ctts = table_optional(table, b"ctts")?;
    let cslg = table_optional(table, b"cslg")?;
    if (ctts.is_some() || cslg.is_some())
        && entries.iter().any(|e| {
            !matches!(
                &e.kind,
                b"hvc1" | b"avc1" | b"vvc1" | b"av01" | b"mjpg" | b"j2ki" | b"uncv"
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

    let Offsets {
        times,
        min,
        max,
        hidden,
    } = offsets(ctts, entries, samples, duration)?;
    let map = resolve(samples, duration, &times, hidden)?;
    if let Some(data) = cslg {
        validate_bounds(data, min, max, map.origin, duration)?;
    }
    Ok(map)
}

pub(super) struct Offsets {
    pub times: Vec<i64>,
    min: i64,
    max: i64,
    pub hidden: usize,
}

// A hybrid movie may reorder a picture from its initial sample table
// across the first fragment. Defer sorting until all times are known.
pub(super) fn offsets(
    ctts: &[u8],
    entries: &[super::SequenceEntry<'_>],
    samples: &[SequenceSample<'_>],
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
    let mut times = Vec::new();
    times.try_reserve_exact(count).map_err(|_| Error::Limit)?;
    let (mut min, mut max) = (i64::MAX, i64::MIN);
    let mut hidden = 0;
    let mut hidden_ticks = 0;
    for _ in 0..runs {
        let n = r.uint(4)?;
        let raw = r.uint(4)? as u32;
        if n == 0 || n > count - times.len() {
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
            if samples[times.len()..times.len() + n]
                .iter()
                .any(|s| &entries[s.description_index as usize - 1].kind != b"hvc1")
            {
                return Err(Error::Unsupported("non-output marker requires HEVC"));
            }
            hidden += n;
            for s in &samples[times.len()..times.len() + n] {
                hidden_ticks += u64::from(s.decode_duration);
            }
            times.resize(times.len() + n, i64::MIN);
        } else {
            min = min.min(offset);
            max = max.max(offset);
            // DTS <= MAX_SAMPLES * u32::MAX, so even unsigned offsets fit.
            for s in &samples[times.len()..times.len() + n] {
                times.push(s.dts as i64 + offset);
            }
        }
    }
    if times.len() != count || hidden == count || decode_end - hidden_ticks != duration {
        return Err(Error::Invalid("composition count or duration"));
    }

    Ok(Offsets {
        times,
        min,
        max,
        hidden,
    })
}

// Both ctts and fragmented trun offsets feed the same presentation index.
// The caller bounds decode times, verifies media duration and marks hidden
// HEVC samples with i64::MIN before passing the physical times here.
pub(super) fn resolve(
    samples: &mut [SequenceSample<'_>],
    duration: u64,
    times: &[i64],
    hidden: usize,
) -> Result<Composition> {
    let count = samples.len();
    if times.len() != count || hidden >= count {
        return Err(Error::Invalid("composition count or duration"));
    }
    let mut map = Composition::default();
    for v in [&mut map.order, &mut map.inverse, &mut map.limits] {
        v.try_reserve_exact(count).map_err(|_| Error::Limit)?;
    }
    map.order.extend(0..count);
    if hidden == 0 {
        map.order.sort_unstable_by_key(|&i| times[i]);
    } else {
        // Leave non-output slots at their physical index. Sort visible
        // pictures only, using inverse as scratch until ranks are known.
        map.visible
            .try_reserve_exact(count - hidden)
            .map_err(|_| Error::Limit)?;
        map.visible
            .extend((0..count).filter(|&i| times[i] != i64::MIN));
        map.preroll = map.visible[0];
        map.inverse.extend_from_slice(&map.visible);
        map.inverse.sort_unstable_by_key(|&i| times[i]);
        for (&slot, &physical) in map.visible.iter().zip(&map.inverse) {
            map.order[slot] = physical;
        }
    }
    map.inverse.resize(count, 0);
    map.origin = times[map.order[map.preroll]];
    let mut limit = 0;
    let mut display = 0;
    for (rank, &i) in map.order.iter().enumerate() {
        limit = limit.max(i + 1);
        map.limits.push(limit);
        map.inverse[i] = rank;
        let sample = &mut samples[i];
        if times[i] == i64::MIN {
            sample.pts = 0;
            sample.duration = 0;
            continue;
        }
        sample.pts = (times[i] - map.origin) as u64;
        display += 1;
        let end = if display == count - hidden {
            duration
        } else {
            (times[map.physical(map.slot(display))] - map.origin) as u64
        };
        sample.duration = end
            .checked_sub(sample.pts)
            .and_then(|d| u32::try_from(d).ok())
            .filter(|&d| d != 0)
            .ok_or(Error::Invalid("duplicate or out-of-range composition time"))?;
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
