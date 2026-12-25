// SPDX-License-Identifier: LGPL-3.0-or-later
//! The bitstream stays in decode order. Index the permutation once, even for
//! overlapping edits. No extra arrays for ordinary tracks without offsets.
use super::{Error, Reader, Result, SequenceSample, table_optional, ticks};

#[derive(Debug, Default)]
pub(super) struct Composition {
    pub origin: i64,
    pub preroll: usize,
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
        if range.start < self.preroll {
            return Err(Error::Unsupported("decoder run with preroll"));
        }
        let mut result = Self::default();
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

    pub fn partition(
        &self,
        samples: &[SequenceSample<'_>],
        pred: impl Fn(&SequenceSample<'_>) -> bool,
    ) -> usize {
        if self.order.is_empty() {
            samples.partition_point(pred)
        } else {
            self.order.partition_point(|&i| pred(&samples[i]))
        }
    }
}

pub(super) fn parse(
    table: &[u8],
    codec: [u8; 4],
    samples: &mut [SequenceSample<'_>],
    duration: u64,
) -> Result<Composition> {
    let ctts = table_optional(table, b"ctts")?;
    let cslg = table_optional(table, b"cslg")?;
    if (ctts.is_some() || cslg.is_some()) && !matches!(&codec, b"hvc1" | b"av01") {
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
    let mut preroll = 0;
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
        // in v1. Support a leading decode-only prefix, never an interior hole.
        if offset == i64::from(i32::MIN) {
            if &codec != b"hvc1" {
                return Err(Error::Unsupported("AV1 non-output marker"));
            }
            if times.len() != preroll {
                return Err(Error::Unsupported("interior non-output sample"));
            }
            preroll += n;
            times.resize(preroll, i64::MIN);
        } else {
            min = min.min(offset);
            max = max.max(offset);
            // DTS <= MAX_SAMPLES * u32::MAX, so even unsigned offsets fit.
            for s in &samples[times.len()..times.len() + n] {
                times.push(s.dts as i64 + offset);
            }
        }
    }
    if times.len() != count || preroll == count || decode_end - samples[preroll].dts != duration {
        return Err(Error::Invalid("composition count or duration"));
    }

    let mut map = Composition {
        preroll,
        ..Composition::default()
    };
    for v in [&mut map.order, &mut map.inverse, &mut map.limits] {
        v.try_reserve_exact(count).map_err(|_| Error::Limit)?;
    }
    map.order.extend(0..count);
    map.order[preroll..].sort_unstable_by_key(|&i| times[i]);
    map.inverse.resize(count, 0);
    map.origin = times[map.order[preroll]];
    if let Some(data) = cslg {
        validate_bounds(data, min, max, map.origin, duration)?;
    }
    let mut limit = 0;
    for (rank, &i) in map.order.iter().enumerate() {
        limit = limit.max(i + 1);
        map.limits.push(limit);
        map.inverse[i] = rank;
        let sample = &mut samples[i];
        if rank < preroll {
            sample.pts = 0;
            sample.duration = 0;
            continue;
        }
        sample.pts = (times[i] - map.origin) as u64;
        let end = map
            .order
            .get(rank + 1)
            .map_or(duration, |&j| (times[j] - map.origin) as u64);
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
